// SPDX-License-Identifier: Apache-2.0
//! Async length-prefixed TCP client for the authoritative room server.

use std::collections::VecDeque;
use std::time::Duration;

use mhqs_protocol::{msg_kind, ClientHello, Envelope, ServerHello, PROTOCOL_VERSION};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::{encode_frame, FrameDecoder, NetError};

pub const DEFAULT_RECV_TIMEOUT: Duration = Duration::from_secs(5);
const READ_CHUNK: usize = 4096;

fn io_err(err: std::io::Error) -> NetError {
    NetError::Io(err.to_string())
}

/// Client connection to one room server. Each `send` increments the envelope
/// sequence number; incoming frames are decoded incrementally.
pub struct NetClient {
    stream: TcpStream,
    decoder: FrameDecoder,
    pending: VecDeque<Vec<u8>>,
    out_seq: u64,
    bytes_received: u64,
}

impl NetClient {
    pub async fn connect(addr: &str) -> Result<Self, NetError> {
        let stream = TcpStream::connect(addr).await.map_err(io_err)?;
        let _ = stream.set_nodelay(true);
        Ok(Self {
            stream,
            decoder: FrameDecoder::new(),
            pending: VecDeque::new(),
            out_seq: 0,
            bytes_received: 0,
        })
    }

    /// Sequence number that the next `send` will use.
    pub fn next_seq(&self) -> u64 {
        self.out_seq + 1
    }

    /// Total bytes read from the socket so far (including frame headers).
    pub fn bytes_received(&self) -> u64 {
        self.bytes_received
    }

    /// Reset the received-byte counter (useful for steady-state bandwidth).
    pub fn reset_bytes_received(&mut self) {
        self.bytes_received = 0;
    }

    /// Send one envelope with the next sequence number.
    pub async fn send(&mut self, kind: &str, payload: Value) -> Result<Envelope, NetError> {
        self.out_seq += 1;
        let envelope = Envelope::new(self.out_seq, kind, payload);
        self.send_envelope(&envelope).await?;
        Ok(envelope)
    }

    /// Send a pre-built envelope (useful for negative/protocol tests).
    pub async fn send_envelope(&mut self, envelope: &Envelope) -> Result<(), NetError> {
        let text = envelope
            .to_json()
            .map_err(|err| NetError::Protocol(err.to_string()))?;
        self.send_bytes(text.as_bytes()).await
    }

    /// Send raw bytes as one frame.
    pub async fn send_bytes(&mut self, payload: &[u8]) -> Result<(), NetError> {
        let frame = encode_frame(payload)?;
        self.stream.write_all(&frame).await.map_err(io_err)?;
        self.stream.flush().await.map_err(io_err)?;
        Ok(())
    }

    /// Perform the protocol hello handshake and return the server hello.
    pub async fn hello(&mut self, client_name: &str) -> Result<ServerHello, NetError> {
        let hello = ClientHello {
            protocol: PROTOCOL_VERSION,
            client_name: client_name.to_string(),
        };
        let payload =
            serde_json::to_value(hello).map_err(|err| NetError::Protocol(err.to_string()))?;
        self.send(msg_kind::HELLO, payload).await?;
        let reply = self.recv().await?;
        if reply.kind == msg_kind::ERROR {
            return Err(NetError::Protocol(reply.payload.to_string()));
        }
        if reply.kind != msg_kind::HELLO {
            return Err(NetError::Protocol(format!(
                "expected hello, got `{}`",
                reply.kind
            )));
        }
        serde_json::from_value(reply.payload).map_err(|err| NetError::Protocol(err.to_string()))
    }

    fn pop_frame(&mut self) -> Result<Option<Vec<u8>>, NetError> {
        if let Some(frame) = self.pending.pop_front() {
            return Ok(Some(frame));
        }
        self.decoder.try_next()
    }

    fn decode_frame(frame: &[u8]) -> Result<Envelope, NetError> {
        let text = std::str::from_utf8(frame)
            .map_err(|err| NetError::Protocol(format!("non-utf8 frame: {err}")))?;
        Envelope::from_json(text).map_err(|err| NetError::Protocol(err.to_string()))
    }

    /// Receive the next envelope using the default timeout.
    pub async fn recv(&mut self) -> Result<Envelope, NetError> {
        self.recv_timeout(DEFAULT_RECV_TIMEOUT).await
    }

    /// Receive the next envelope, waiting at most `timeout`.
    pub async fn recv_timeout(&mut self, timeout: Duration) -> Result<Envelope, NetError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(frame) = self.pop_frame()? {
                return Self::decode_frame(&frame);
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(NetError::Timeout);
            }
            let mut buf = [0u8; READ_CHUNK];
            let read = tokio::time::timeout(remaining, self.stream.read(&mut buf))
                .await
                .map_err(|_| NetError::Timeout)?
                .map_err(io_err)?;
            if read == 0 {
                return Err(NetError::Io("connection closed by server".into()));
            }
            self.bytes_received += read as u64;
            let frames = self.decoder.feed(&buf[..read])?;
            self.pending.extend(frames);
        }
    }

    /// Receive envelopes until one satisfies `predicate` or `timeout` elapses.
    pub async fn recv_until<F>(
        &mut self,
        timeout: Duration,
        mut predicate: F,
    ) -> Result<Envelope, NetError>
    where
        F: FnMut(&Envelope) -> bool,
    {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(NetError::Timeout);
            }
            let envelope = self.recv_timeout(remaining).await?;
            if predicate(&envelope) {
                return Ok(envelope);
            }
        }
    }

    /// Close the write side, signalling a clean disconnect to the server.
    pub async fn shutdown(&mut self) {
        let _ = self.stream.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_feed_buffers_until_frame_is_complete() {
        let mut stream = encode_frame(b"one").unwrap();
        stream.extend_from_slice(&encode_frame(b"two!").unwrap());
        let mut decoder = FrameDecoder::new();
        assert!(decoder.feed(&stream[..6]).unwrap().is_empty());
        assert_eq!(decoder.pending_bytes(), 6);
        assert_eq!(decoder.try_next().unwrap(), None);
        let frames = decoder.feed(&stream[6..8]).unwrap();
        assert_eq!(frames, vec![b"one".to_vec()]);
        assert_eq!(decoder.pending_bytes(), 1);
        assert_eq!(decoder.try_next().unwrap(), None);
    }
}
