//! Validated Discord snowflake identifiers.
//!
//! Discord identifies channels, users, messages, and OAuth applications using unsigned 64-bit
//! integer snowflakes serialized as ASCII decimal strings. Validating every identifier as a
//! [`Snowflake`] before inserting it into a URL path (`/channels/{id}/messages`) or OAuth query
//! string prevents path traversal, query injection, and SSRF.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::Error;

/// Maximum length of a decimal `u64` Discord snowflake string (`18446744073709551615`).
const MAX_SNOWFLAKE_LEN: usize = 20;

/// A validated Discord snowflake identifier (1–20 ASCII decimal digits, non-zero `u64`).
///
/// Preserves the exact validated digit string (for example `"0123456789"` or
/// `"123456789012345678"`) and validates on both construction and `serde::Deserialize`.
///
/// ```
/// use laravel_rust_discord_core::Snowflake;
///
/// let id = Snowflake::parse("123456789012345678")?;
/// assert_eq!(id.as_str(), "123456789012345678");
/// assert!(Snowflake::parse("../users/@me").is_err());
/// # Ok::<(), laravel_rust_discord_core::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Snowflake(String);

impl Snowflake {
    /// Parses and validates a Discord snowflake from an ASCII digit string.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidSnowflake`] if `raw` is empty, longer than 20 bytes,
    /// contains non-digit characters, overflows `u64`, or parses to `0`.
    pub fn parse(raw: &str) -> Result<Self, Error> {
        if raw.is_empty() {
            return Err(Error::InvalidSnowflake("snowflake must not be empty"));
        }
        if raw.len() > MAX_SNOWFLAKE_LEN {
            return Err(Error::InvalidSnowflake(
                "snowflake must be at most 20 ASCII digits",
            ));
        }
        if !raw.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::InvalidSnowflake(
                "snowflake must contain only ASCII decimal digits",
            ));
        }
        let parsed = raw
            .parse::<u64>()
            .map_err(|_| Error::InvalidSnowflake("snowflake overflows unsigned 64-bit integer"))?;
        if parsed == 0 {
            return Err(Error::InvalidSnowflake("snowflake must be non-zero"));
        }
        Ok(Self(raw.to_owned()))
    }

    /// Creates a [`Snowflake`] from a non-zero `u64`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidSnowflake`] if `value` is `0`.
    pub fn from_u64(value: u64) -> Result<Self, Error> {
        if value == 0 {
            return Err(Error::InvalidSnowflake("snowflake must be non-zero"));
        }
        Ok(Self(value.to_string()))
    }

    /// Returns the validated decimal digit string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the parsed numeric value of this snowflake.
    #[must_use]
    pub fn as_u64(&self) -> u64 {
        self.0.parse::<u64>().unwrap_or(0)
    }
}

impl fmt::Display for Snowflake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for Snowflake {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for Snowflake {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl TryFrom<&str> for Snowflake {
    type Error = Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl TryFrom<String> for Snowflake {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl TryFrom<u64> for Snowflake {
    type Error = Error;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        Self::from_u64(value)
    }
}

impl PartialEq<str> for Snowflake {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for Snowflake {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<String> for Snowflake {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}

impl Serialize for Snowflake {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Snowflake {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}
