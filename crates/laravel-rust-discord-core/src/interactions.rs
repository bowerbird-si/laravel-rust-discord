//! Ed25519 signature verification for Discord HTTP interactions.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signature, VerifyingKey};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

/// Default maximum age or future skew of a signed interaction timestamp.
pub const DEFAULT_MAX_CLOCK_SKEW: Duration = Duration::from_secs(300);

/// Default maximum Discord interaction request body size (256 KiB).
pub const DEFAULT_MAX_INTERACTION_BODY_BYTES: usize = 256 * 1024;

// The Ed25519 subgroup order L, encoded in little-endian byte order.
const SCALAR_ORDER: [u8; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
];

/// Why a Discord HTTP interaction could not be authenticated or parsed.
///
/// The diagnostics omit public key and signature bytes, timestamps, and body contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InteractionVerifyError {
    /// The public key is malformed, noncanonical, or has small order.
    #[error("invalid Discord interaction public key")]
    InvalidPublicKey,
    /// The signature is malformed or did not match the key and message.
    #[error("invalid Discord interaction signature")]
    InvalidSignature,
    /// The timestamp is not an ASCII decimal Unix timestamp representable as a `u64`.
    #[error("invalid Discord interaction timestamp")]
    InvalidTimestamp,
    /// The timestamp is too far in the past or future.
    #[error("Discord interaction timestamp is outside the freshness window")]
    TimestampOutsideWindow,
    /// The system clock is before the Unix epoch.
    #[error("system clock is before the Unix epoch")]
    InvalidClock,
    /// The body exceeds the configured byte limit.
    #[error("Discord interaction body is too large")]
    BodyTooLarge,
    /// The signed body is not a JSON object with unique keys.
    #[error("invalid Discord interaction JSON")]
    InvalidJson,
}

/// Verifies Discord's signatures with an application public key and a freshness window.
///
/// Obtain the public key from the Discord Developer Portal. Pass the original header strings and
/// raw request body bytes to [`Self::verify`]. Verification uses only these public inputs,
/// with no private signing key present. Parsing can branch on public input and errors use fixed
/// diagnostics. The verifier checks the canonical scalar bound `S < L` independently of
/// dependency features, then calls `ed25519-dalek`'s `verify_strict`.
#[derive(Clone)]
pub struct InteractionVerifier {
    public_key: VerifyingKey,
    max_clock_skew: Option<Duration>,
    max_body_bytes: usize,
}

impl InteractionVerifier {
    /// Parses a 64-character hexadecimal Ed25519 public key and uses a five-minute window.
    ///
    /// # Errors
    /// Returns [`InteractionVerifyError::InvalidPublicKey`] for invalid hex, a point that cannot
    /// be decompressed, a noncanonical encoding, or a small-order public key.
    pub fn new(public_key: &str) -> Result<Self, InteractionVerifyError> {
        let invalid = InteractionVerifyError::InvalidPublicKey;
        let bytes = decode_hex(public_key).ok_or(invalid)?;
        let public_key = VerifyingKey::from_bytes(&bytes).map_err(|_| invalid)?;
        // Dalek accepts ZIP-215 point encodings when decoding a key. Require the canonical
        // encoding of the decoded point for Discord application keys.
        if public_key.is_weak() || public_key.to_edwards().compress().to_bytes() != bytes {
            return Err(invalid);
        }
        Ok(Self {
            public_key,
            max_clock_skew: Some(DEFAULT_MAX_CLOCK_SKEW),
            max_body_bytes: DEFAULT_MAX_INTERACTION_BODY_BYTES,
        })
    }

    /// Sets the maximum number of body bytes accepted for signature verification.
    #[must_use]
    pub const fn with_max_body_bytes(mut self, max_body_bytes: usize) -> Self {
        self.max_body_bytes = max_body_bytes;
        self
    }

    /// Sets the maximum allowed absolute difference between the timestamp and the clock.
    ///
    /// The clock and timestamp are compared at whole-second precision. Set `None` to skip freshness
    /// checks for offline use. The timestamp format and signature are always checked.
    #[must_use]
    pub const fn with_max_clock_skew(mut self, max_clock_skew: Option<Duration>) -> Self {
        self.max_clock_skew = max_clock_skew;
        self
    }

    /// Verifies the signature over the original timestamp and body bytes using the system clock.
    ///
    /// # Errors
    /// Returns [`InteractionVerifyError`] if the body is too large or the clock, headers, or signature fail verification.
    pub fn verify<'body>(
        &self,
        signature: &str,
        timestamp: &str,
        raw_body: &'body [u8],
    ) -> Result<VerifiedInteraction<'body>, InteractionVerifyError> {
        let now = if self.max_clock_skew.is_some() {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| InteractionVerifyError::InvalidClock)?
                .as_secs()
        } else {
            0
        };
        self.verify_at(signature, timestamp, raw_body, now)
    }

    /// Verifies a signature using the supplied clock time in whole Unix seconds.
    ///
    /// Callers that read from a network should also apply the byte limit while reading.
    ///
    /// # Errors
    /// Returns [`InteractionVerifyError`] if the body is too large or the timestamp or signature fails verification.
    pub fn verify_at<'body>(
        &self,
        signature: &str,
        timestamp: &str,
        raw_body: &'body [u8],
        now: u64,
    ) -> Result<VerifiedInteraction<'body>, InteractionVerifyError> {
        if raw_body.len() > self.max_body_bytes {
            return Err(InteractionVerifyError::BodyTooLarge);
        }
        let unix_seconds = parse_timestamp(timestamp)?;
        if self
            .max_clock_skew
            .is_some_and(|window| unix_seconds.abs_diff(now) > window.as_secs())
        {
            return Err(InteractionVerifyError::TimestampOutsideWindow);
        }
        let invalid = InteractionVerifyError::InvalidSignature;
        let sig_bytes: [u8; 64] = decode_hex(signature).ok_or(invalid)?;
        let signature = Signature::from_bytes(&sig_bytes);
        // Cargo feature unification can enable Dalek's legacy scalar decoding.
        if !is_canonical_scalar(signature.s_bytes()) {
            return Err(invalid);
        }
        // Discord signs plain Ed25519 over these two byte slices in order. Dalek's strict
        // verifier takes one contiguous slice.
        let message = [timestamp.as_bytes(), raw_body].concat();
        self.public_key
            .verify_strict(&message, &signature)
            .map_err(|_| invalid)?;
        Ok(VerifiedInteraction { raw_body })
    }
}

/// A body whose Discord interaction signature was verified.
pub struct VerifiedInteraction<'body> {
    raw_body: &'body [u8],
}

impl VerifiedInteraction<'_> {
    /// Checks whether the authenticated JSON object's top-level `type` is the integer `1`.
    ///
    /// # Errors
    /// Returns [`InteractionVerifyError::InvalidJson`] for malformed JSON, non-object roots, or
    /// duplicate members in any object (including nested objects), or excessive nesting.
    pub fn is_ping(&self) -> Result<bool, InteractionVerifyError> {
        let invalid = InteractionVerifyError::InvalidJson;
        let mut deserializer = serde_json::Deserializer::from_slice(self.raw_body);
        let JsonShape::Object { is_ping } =
            deserializer.deserialize_map(ShapeVisitor).map_err(|_| invalid)?
        else {
            return Err(invalid);
        };
        deserializer.end().map_err(|_| invalid)?;
        Ok(is_ping)
    }
}

fn is_canonical_scalar(scalar: &[u8; 32]) -> bool {
    scalar.iter().rev().cmp(SCALAR_ORDER.iter().rev()) == Ordering::Less
}

fn parse_timestamp(timestamp: &str) -> Result<u64, InteractionVerifyError> {
    let invalid = InteractionVerifyError::InvalidTimestamp;
    if !(1..=20).contains(&timestamp.len()) || !timestamp.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid);
    }
    timestamp.parse().map_err(|_| invalid)
}

fn decode_hex<const N: usize>(value: &str) -> Option<[u8; N]> {
    if value.len() != 2 * N {
        return None;
    }
    let mut decoded = [0; N];
    let (pairs, _) = value.as_bytes().as_chunks::<2>();
    for (byte, &[high, low]) in decoded.iter_mut().zip(pairs) {
        let high = char::from(high).to_digit(16)?;
        let low = char::from(low).to_digit(16)?;
        *byte = (high as u8) << 4 | low as u8;
    }
    Some(decoded)
}

enum JsonShape {
    IntegerOne,
    Object { is_ping: bool },
    Other,
}

impl<'de> Deserialize<'de> for JsonShape {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ShapeVisitor)
    }
}

struct ShapeVisitor;

impl<'de> Visitor<'de> for ShapeVisitor {
    type Value = JsonShape;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let mut keys = HashSet::new();
        let mut is_ping = false;
        while let Some(key) = map.next_key::<String>()? {
            let is_type = key == "type";
            if !keys.insert(key) {
                return Err(de::Error::custom("duplicate JSON member"));
            }
            let value = map.next_value::<JsonShape>()?;
            if is_type {
                is_ping = matches!(value, JsonShape::IntegerOne);
            }
        }
        Ok(JsonShape::Object { is_ping })
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self::Value, S::Error> {
        while seq.next_element::<JsonShape>()?.is_some() {}
        Ok(JsonShape::Other)
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
        Ok(if value == 1 {
            JsonShape::IntegerOne
        } else {
            JsonShape::Other
        })
    }

    fn visit_i64<E: de::Error>(self, _value: i64) -> Result<Self::Value, E> {
        // serde_json delivers non-negative integer literals through visit_u64.
        Ok(JsonShape::Other)
    }

    fn visit_f64<E: de::Error>(self, _value: f64) -> Result<Self::Value, E> {
        Ok(JsonShape::Other)
    }

    fn visit_bool<E: de::Error>(self, _value: bool) -> Result<Self::Value, E> {
        Ok(JsonShape::Other)
    }

    fn visit_str<E: de::Error>(self, _value: &str) -> Result<Self::Value, E> {
        Ok(JsonShape::Other)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(JsonShape::Other)
    }
}

#[cfg(test)]
mod tests {
    use super::{SCALAR_ORDER, is_canonical_scalar};

    #[test]
    fn scalar_comparison_is_strict_and_little_endian() {
        let mut below_order = SCALAR_ORDER;
        below_order[0] -= 1;
        let mut above_order = SCALAR_ORDER;
        above_order[0] += 1;
        let mut lower_high_byte = [0xff; 32];
        lower_high_byte[31] = 0x0f;

        assert!(is_canonical_scalar(&[0; 32]));
        assert!(is_canonical_scalar(&below_order));
        assert!(is_canonical_scalar(&lower_high_byte));
        assert!(!is_canonical_scalar(&SCALAR_ORDER));
        assert!(!is_canonical_scalar(&above_order));
        assert!(!is_canonical_scalar(&[0xff; 32]));
    }
}
