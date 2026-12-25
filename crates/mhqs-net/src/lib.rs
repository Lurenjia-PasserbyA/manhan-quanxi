// SPDX-License-Identifier: Apache-2.0
//! Transport-agnostic framing, rate limiting and the async TCP room client.

pub mod client;

pub use client::NetClient;

use thiserror::Error;

/// Hard cap on a single frame payload (defends against length-prefix abuse).
pub const MAX_FRAME_BYTES: usize = 128 * 1024;
/// Length prefix width (big-endian u32).
pub const HEADER_BYTES: usize = 4;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum NetError {
    #[error("frame too large: {size} bytes (max {MAX_FRAME_BYTES})")]
    FrameTooLarge { size: usize },
    #[error("incomplete frame header: {have} of {HEADER_BYTES} bytes")]
    IncompleteHeader { have: usize },
    #[error("io error: {0}")]
    Io(String),
    #[error("network operation timed out")]
    Timeout,
    #[error("protocol error: {0}")]
    Protocol(String),
}

/// Encode one length-prefixed frame.
pub fn encode_frame(payload: &[u8]) -> Result<Vec<u8>, NetError> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(NetError::FrameTooLarge {
            size: payload.len(),
        });
    }
    let mut out = Vec::with_capacity(HEADER_BYTES + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Incremental decoder tolerant of arbitrary TCP chunk boundaries.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pending_bytes(&self) -> usize {
        self.buf.len()
    }

    /// Pop one complete frame already buffered, if any.
    pub fn try_next(&mut self) -> Result<Option<Vec<u8>>, NetError> {
        if self.buf.len() < HEADER_BYTES {
            return Ok(None);
        }
        let len = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
        if len > MAX_FRAME_BYTES {
            // Drop the connection state rather than buffering garbage.
            self.buf.clear();
            return Err(NetError::FrameTooLarge { size: len });
        }
        let total = HEADER_BYTES + len;
        if self.buf.len() < total {
            return Ok(None);
        }
        let frame = self.buf[HEADER_BYTES..total].to_vec();
        self.buf.drain(..total);
        Ok(Some(frame))
    }

    /// Feed bytes and return every complete frame now available.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, NetError> {
        self.buf.extend_from_slice(bytes);
        let mut frames = Vec::new();
        while let Some(frame) = self.try_next()? {
            frames.push(frame);
        }
        Ok(frames)
    }

    /// Peek the declared length of the next pending frame.
    pub fn next_frame_len(&self) -> Result<Option<usize>, NetError> {
        if self.buf.len() < HEADER_BYTES {
            return Ok(None);
        }
        let len = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
        if len > MAX_FRAME_BYTES {
            return Err(NetError::FrameTooLarge { size: len });
        }
        Ok(Some(len))
    }
}

/// Token bucket used to rate-limit client input rates server-side.
#[derive(Debug, Clone)]
pub struct TokenBucket {
    capacity: f32,
    tokens: f32,
    refill_per_second: f32,
    last_time: f32,
}

impl TokenBucket {
    pub fn new(capacity: f32, refill_per_second: f32) -> Self {
        let capacity = capacity.max(1.0);
        Self {
            capacity,
            tokens: capacity,
            refill_per_second: refill_per_second.max(0.0),
            last_time: 0.0,
        }
    }

    /// Try to consume `amount` tokens at time `now_seconds`.
    pub fn try_consume(&mut self, now_seconds: f32, amount: f32) -> bool {
        let dt = (now_seconds - self.last_time).max(0.0);
        self.last_time = now_seconds;
        self.tokens = (self.tokens + dt * self.refill_per_second).min(self.capacity);
        if amount <= self.tokens {
            self.tokens -= amount;
            true
        } else {
            false
        }
    }

    pub fn tokens(&self) -> f32 {
        self.tokens
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_arbitrary_chunking() {
        let a = encode_frame(b"hello").unwrap();
        let b = encode_frame(b"world!!").unwrap();
        let mut stream = Vec::new();
        stream.extend_from_slice(&a);
        stream.extend_from_slice(&b);

        // Feed byte-by-byte the first time.
        let mut decoder = FrameDecoder::new();
        let mut frames = Vec::new();
        for byte in &stream {
            frames.extend(decoder.feed(std::slice::from_ref(byte)).unwrap());
        }
        assert_eq!(frames, vec![b"hello".to_vec(), b"world!!".to_vec()]);
        assert_eq!(decoder.pending_bytes(), 0);

        // All at once also works.
        let mut once = FrameDecoder::new();
        let frames = once.feed(&stream).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1], b"world!!");
        assert_eq!(once.next_frame_len().unwrap(), None);
    }

    #[test]
    fn oversized_frames_are_rejected() {
        assert!(matches!(
            encode_frame(&vec![0u8; MAX_FRAME_BYTES + 1]),
            Err(NetError::FrameTooLarge { .. })
        ));
        let mut decoder = FrameDecoder::new();
        let mut bad = ((MAX_FRAME_BYTES + 1) as u32).to_be_bytes().to_vec();
        bad.push(0);
        assert!(matches!(
            decoder.feed(&bad),
            Err(NetError::FrameTooLarge { .. })
        ));
        assert_eq!(decoder.pending_bytes(), 0);
        let empty = encode_frame(b"").unwrap();
        assert_eq!(
            FrameDecoder::new().feed(&empty).unwrap(),
            vec![Vec::<u8>::new()]
        );
    }

    #[test]
    fn token_bucket_limits_bursts_and_refills() {
        let mut bucket = TokenBucket::new(5.0, 10.0);
        for _ in 0..5 {
            assert!(bucket.try_consume(0.0, 1.0));
        }
        assert!(!bucket.try_consume(0.0, 1.0));
        // Half a second refills five tokens.
        assert!(bucket.try_consume(0.5, 5.0));
        assert!(!bucket.try_consume(0.5, 1.0));
        // Never exceeds capacity after a long idle.
        assert!(bucket.try_consume(100.0, 5.0));
        assert!(!bucket.try_consume(100.0, 1.0));
    }
}
