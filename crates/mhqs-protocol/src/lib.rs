// SPDX-License-Identifier: Apache-2.0
//! Wire protocol: versioned envelope, message kinds, hello/version negotiation
//! and stable error codes. Shared by client, server and MCP tooling.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub mod messages;
pub use messages::*;

/// Bumped whenever the wire format changes incompatibly.
pub const PROTOCOL_VERSION: u32 = 1;
/// Maximum accepted JSON payload size for one envelope.
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
/// Schema tag carried by every envelope.
pub const PROTOCOL_TAG: &str = "mhqs.protocol.v1";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("failed to encode envelope: {0}")]
    Encode(String),
    #[error("failed to decode envelope: {0}")]
    Decode(String),
    #[error("unexpected protocol tag `{0}` (expected `{PROTOCOL_TAG}`)")]
    BadTag(String),
    #[error("payload too large: {size} bytes (max {MAX_PAYLOAD_BYTES})")]
    TooLarge { size: usize },
    #[error("protocol version mismatch: server speaks v{server}, client speaks v{client}")]
    VersionMismatch { server: u32, client: u32 },
    #[error("empty message kind")]
    EmptyKind,
}

/// Stable error codes returned to clients. Input validation is server-side;
/// clients cannot grant themselves progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum ErrorCode {
    BadRequest = 4000,
    Unauthorized = 4001,
    RateLimited = 4002,
    InvalidInput = 4003,
    OutOfRange = 4004,
    ActionRejected = 4005,
    NotFound = 4006,
    VersionMismatch = 4100,
    RoomNotFound = 3000,
    RoomFull = 3001,
    NotInRoom = 3002,
    ReconnectExpired = 3003,
    AlreadyInRoom = 3004,
    MapUnavailable = 8000,
    ViewNotAllowed = 8001,
    SkinUnavailable = 8002,
    ThemeUnavailable = 8003,
    RegionInvalid = 8004,
    ReportRateLimited = 5002,
    UploadRateLimited = 5001,
    UploadUnsupportedFormat = 6001,
    UploadTooLarge = 6002,
    UploadHashConflict = 6003,
    UploadStorageFailed = 6004,
    AssetNotApproved = 7001,
    AssetNotFound = 7002,
    AssetTakenDown = 7003,
    BanquetCooldown = 9001,
    BanquetEventInvalid = 9002,
    Internal = 5000,
}

impl Serialize for ErrorCode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(self.as_u32())
    }
}

impl<'de> Deserialize<'de> for ErrorCode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = u32::deserialize(deserializer)?;
        Ok(match raw {
            3000 => ErrorCode::RoomNotFound,
            3001 => ErrorCode::RoomFull,
            3002 => ErrorCode::NotInRoom,
            3003 => ErrorCode::ReconnectExpired,
            3004 => ErrorCode::AlreadyInRoom,
            4000 => ErrorCode::BadRequest,
            4001 => ErrorCode::Unauthorized,
            4002 => ErrorCode::RateLimited,
            4003 => ErrorCode::InvalidInput,
            4004 => ErrorCode::OutOfRange,
            4005 => ErrorCode::ActionRejected,
            4006 => ErrorCode::NotFound,
            4100 => ErrorCode::VersionMismatch,
            5000 => ErrorCode::Internal,
            5001 => ErrorCode::UploadRateLimited,
            5002 => ErrorCode::ReportRateLimited,
            6001 => ErrorCode::UploadUnsupportedFormat,
            6002 => ErrorCode::UploadTooLarge,
            6003 => ErrorCode::UploadHashConflict,
            6004 => ErrorCode::UploadStorageFailed,
            7001 => ErrorCode::AssetNotApproved,
            7002 => ErrorCode::AssetNotFound,
            7003 => ErrorCode::AssetTakenDown,
            8000 => ErrorCode::MapUnavailable,
            8001 => ErrorCode::ViewNotAllowed,
            8002 => ErrorCode::SkinUnavailable,
            8003 => ErrorCode::ThemeUnavailable,
            8004 => ErrorCode::RegionInvalid,
            9001 => ErrorCode::BanquetCooldown,
            9002 => ErrorCode::BanquetEventInvalid,
            _ => ErrorCode::Internal,
        })
    }
}

impl ErrorCode {
    pub fn as_u32(self) -> u32 {
        self as u32
    }

    pub fn label(self) -> &'static str {
        match self {
            ErrorCode::BadRequest => "bad_request",
            ErrorCode::Unauthorized => "unauthorized",
            ErrorCode::RateLimited => "rate_limited",
            ErrorCode::InvalidInput => "invalid_input",
            ErrorCode::OutOfRange => "out_of_range",
            ErrorCode::ActionRejected => "action_rejected",
            ErrorCode::NotFound => "not_found",
            ErrorCode::VersionMismatch => "version_mismatch",
            ErrorCode::RoomNotFound => "room_not_found",
            ErrorCode::RoomFull => "room_full",
            ErrorCode::NotInRoom => "not_in_room",
            ErrorCode::ReconnectExpired => "reconnect_expired",
            ErrorCode::AlreadyInRoom => "already_in_room",
            ErrorCode::MapUnavailable => "map_unavailable",
            ErrorCode::ViewNotAllowed => "view_not_allowed",
            ErrorCode::SkinUnavailable => "skin_unavailable",
            ErrorCode::ThemeUnavailable => "theme_unavailable",
            ErrorCode::RegionInvalid => "region_invalid",
            ErrorCode::UploadRateLimited => "upload_rate_limited",
            ErrorCode::ReportRateLimited => "report_rate_limited",
            ErrorCode::UploadUnsupportedFormat => "upload_unsupported_format",
            ErrorCode::UploadTooLarge => "upload_too_large",
            ErrorCode::UploadHashConflict => "upload_hash_conflict",
            ErrorCode::UploadStorageFailed => "upload_storage_failed",
            ErrorCode::AssetNotApproved => "asset_not_approved",
            ErrorCode::AssetNotFound => "asset_not_found",
            ErrorCode::AssetTakenDown => "asset_taken_down",
            ErrorCode::BanquetCooldown => "banquet_cooldown",
            ErrorCode::BanquetEventInvalid => "banquet_event_invalid",
            ErrorCode::Internal => "internal",
        }
    }
}

/// Error payload carried inside an envelope of kind `error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerError {
    pub code: ErrorCode,
    pub message: String,
}

impl ServerError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// One protocol message on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    /// Always `PROTOCOL_TAG`.
    pub protocol: String,
    /// Monotonic per-connection sequence number (starts at 1).
    pub seq: u64,
    /// Message kind such as `hello`, `input`, `snapshot`, `error`.
    pub kind: String,
    /// Kind-specific JSON payload.
    pub payload: Value,
}

impl Envelope {
    pub fn new(seq: u64, kind: impl Into<String>, payload: Value) -> Self {
        Self {
            protocol: PROTOCOL_TAG.to_string(),
            seq,
            kind: kind.into(),
            payload,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.protocol != PROTOCOL_TAG {
            return Err(ProtocolError::BadTag(self.protocol.clone()));
        }
        if self.kind.trim().is_empty() {
            return Err(ProtocolError::EmptyKind);
        }
        Ok(())
    }

    pub fn to_json(&self) -> Result<String, ProtocolError> {
        self.validate()?;
        let text =
            serde_json::to_string(self).map_err(|err| ProtocolError::Encode(err.to_string()))?;
        if text.len() > MAX_PAYLOAD_BYTES {
            return Err(ProtocolError::TooLarge { size: text.len() });
        }
        Ok(text)
    }

    pub fn from_json(text: &str) -> Result<Self, ProtocolError> {
        if text.len() > MAX_PAYLOAD_BYTES {
            return Err(ProtocolError::TooLarge { size: text.len() });
        }
        let envelope: Envelope =
            serde_json::from_str(text).map_err(|err| ProtocolError::Decode(err.to_string()))?;
        envelope.validate()?;
        Ok(envelope)
    }

    pub fn error(seq: u64, error: ServerError) -> Self {
        Self::new(
            seq,
            "error",
            serde_json::to_value(error).unwrap_or(Value::Null),
        )
    }

    #[allow(clippy::result_large_err)]
    pub fn decode_error(&self) -> Result<ServerError, ProtocolError> {
        serde_json::from_value(self.payload.clone())
            .map_err(|err| ProtocolError::Decode(err.to_string()))
    }
}

/// Client handshake payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientHello {
    pub protocol: u32,
    pub client_name: String,
}

/// Server handshake payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerHello {
    pub protocol: u32,
    pub server_name: String,
    pub tick_rate: u32,
}

/// Accept only exact protocol version matches in M1 (rolling upgrades come
/// later with an explicit compatibility table).
pub fn negotiate(client: &ClientHello) -> Result<ServerHello, ProtocolError> {
    if client.protocol != PROTOCOL_VERSION {
        return Err(ProtocolError::VersionMismatch {
            server: PROTOCOL_VERSION,
            client: client.protocol,
        });
    }
    Ok(ServerHello {
        protocol: PROTOCOL_VERSION,
        server_name: "mhqs-server".to_string(),
        tick_rate: 30,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_roundtrip_and_validation() {
        let env = Envelope::new(
            1,
            "hello",
            serde_json::json!({"protocol": PROTOCOL_VERSION}),
        );
        let text = env.to_json().unwrap();
        let decoded = Envelope::from_json(&text).unwrap();
        assert_eq!(decoded, env);

        let mut bad = env.clone();
        bad.protocol = "other".into();
        assert!(matches!(bad.validate(), Err(ProtocolError::BadTag(_))));
        let mut empty_kind = env.clone();
        empty_kind.kind = "  ".into();
        assert_eq!(empty_kind.validate(), Err(ProtocolError::EmptyKind));
        assert!(matches!(
            Envelope::from_json("not json"),
            Err(ProtocolError::Decode(_))
        ));
        let huge = format!(
            "{{\"protocol\":\"{PROTOCOL_TAG}\",\"seq\":1,\"kind\":\"x\",\"payload\":\"{}\"}}",
            "a".repeat(MAX_PAYLOAD_BYTES)
        );
        assert!(matches!(
            Envelope::from_json(&huge),
            Err(ProtocolError::TooLarge { .. })
        ));
    }

    #[test]
    fn errors_roundtrip_with_stable_codes() {
        let err = ServerError::new(ErrorCode::OutOfRange, "too far from station");
        let env = Envelope::error(7, err.clone());
        let text = env.to_json().unwrap();
        let decoded = Envelope::from_json(&text).unwrap();
        assert_eq!(decoded.kind, "error");
        assert_eq!(decoded.decode_error().unwrap(), err);
        assert_eq!(ErrorCode::BadRequest.as_u32(), 4000);
        assert_eq!(ErrorCode::VersionMismatch.label(), "version_mismatch");
        let value = serde_json::to_value(ErrorCode::RateLimited).unwrap();
        assert_eq!(value, 4002);
    }

    #[test]
    fn version_negotiation_rejects_mismatch() {
        let ok = ClientHello {
            protocol: PROTOCOL_VERSION,
            client_name: "mhqs-client".into(),
        };
        let hello = negotiate(&ok).unwrap();
        assert_eq!(hello.protocol, PROTOCOL_VERSION);
        assert_eq!(hello.tick_rate, 30);

        let bad = ClientHello {
            protocol: PROTOCOL_VERSION + 1,
            client_name: "future".into(),
        };
        assert!(matches!(
            negotiate(&bad),
            Err(ProtocolError::VersionMismatch { .. })
        ));
    }
}
