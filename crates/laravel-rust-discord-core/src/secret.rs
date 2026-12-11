//! Secret bot token wrapper and fail-closed redaction helpers.
//!
//! Discord authenticates REST requests with the `Authorization: Bot <token>` header and
//! gateway identify frames with `{"op":2,"d":{"token":"<token>",...}}`. This module validates
//! tokens before they reach any header or JSON frame, stores them in zeroizing memory, and
//! strips raw, partial, or percent-encoded credentials from errors and `Debug` output.

use std::fmt;

use zeroize::Zeroizing;

use crate::error::Error;

/// Maximum accepted length of a Discord bot token in bytes.
const MAX_TOKEN_LEN: usize = 256;

/// Placeholder substituted whenever a bot token is redacted from a string.
pub const REDACTED: &str = "[redacted]";

/// Safe diagnostic used when a peer-supplied error message contains credential-like text.
pub const WITHHELD_DESCRIPTION: &str = "error description withheld";

/// A validated Discord bot token that redacts itself from [`fmt::Debug`] and zeroizes its
/// backing buffer on drop.
///
/// Intentionally implements neither [`fmt::Display`] nor `serde::Serialize` so it can never
/// leak into logs, formatted strings, or serialized notification summaries. Call
/// [`BotToken::expose_secret`] only when building an outbound HTTP header or gateway frame.
#[derive(Clone)]
pub struct BotToken(Zeroizing<String>);

impl BotToken {
    /// Validates and wraps a Discord bot token.
    ///
    /// Accepts non-empty ASCII tokens up to 256 bytes consisting only of letters, digits,
    /// `.`, `_`, `-`, `:`, and `=`. Rejects whitespace, control characters (preventing HTTP
    /// header injection), path separators (`/` or `\`), quotes, and `..`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingToken`] if the token is empty or whitespace-only, or
    /// [`Error::InvalidToken`] if it exceeds length limits or contains disallowed characters.
    pub fn new(raw: impl Into<String>) -> Result<Self, Error> {
        let token = raw.into();
        validate_token(&token)?;
        Ok(Self(Zeroizing::new(token)))
    }

    /// Exposes the raw token string for outbound request construction.
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        self.0.as_str()
    }
}

impl PartialEq for BotToken {
    fn eq(&self, other: &Self) -> bool {
        constant_time_eq(self.0.as_bytes(), other.0.as_bytes())
    }
}

impl Eq for BotToken {}

impl fmt::Debug for BotToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BotToken([redacted])")
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(crate) fn validate_token(token: &str) -> Result<(), Error> {
    if token.trim().is_empty() {
        return Err(Error::MissingToken);
    }
    if token.len() > MAX_TOKEN_LEN {
        return Err(Error::InvalidToken("token exceeds 256 bytes"));
    }
    if !token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'='))
    {
        return Err(Error::InvalidToken(
            "token may only contain ASCII letters, digits, '.', '_', '-', ':' and '='",
        ));
    }
    if token.contains("..") {
        return Err(Error::InvalidToken("token must not contain '..'"));
    }
    Ok(())
}

/// Redacts occurrences of `token` (raw, percent-encoded in upper/lower hex) and any
/// three-segment Discord bot token shape from `text`.
#[must_use]
pub fn redact_token(text: &str, token: &str) -> String {
    let mut out = redact_discord_token_shapes(text);
    if token.is_empty() {
        return out;
    }

    out = out.replace(token, REDACTED);

    let encoded_upper = percent_encode_token(token, true);
    if encoded_upper != token {
        out = out.replace(&encoded_upper, REDACTED);
    }
    let encoded_lower = percent_encode_token(token, false);
    if encoded_lower != token && encoded_lower != encoded_upper {
        out = out.replace(&encoded_lower, REDACTED);
    }

    out
}

/// Sanitizes an untrusted peer-supplied Discord error message fail-closed.
///
/// Preserves short, plain printable API error messages (such as `"Unknown Channel"` or
/// `"You are being rate limited."`), while returning [`WITHHELD_DESCRIPTION`] whenever the
/// text could disclose credentials (oversized text, control characters, percent-encoding,
/// URLs, `Authorization` headers, Discord token shapes, or fragments of `token`).
#[must_use]
pub fn sanitize_peer_message(raw: &str, token: &str) -> String {
    if raw.len() > 256 || raw.chars().any(char::is_control) {
        return WITHHELD_DESCRIPTION.to_owned();
    }

    let decoded = percent_decode_lossy(raw);
    for candidate in [raw, decoded.as_str()] {
        let lower = candidate.to_ascii_lowercase();
        if lower.contains("http://")
            || lower.contains("https://")
            || lower.contains("ws://")
            || lower.contains("wss://")
            || lower.contains("authorization")
            || contains_discord_token_shape(candidate)
            || contains_token_fragment(candidate, token)
        {
            return WITHHELD_DESCRIPTION.to_owned();
        }
    }

    if raw.contains('%') {
        return WITHHELD_DESCRIPTION.to_owned();
    }

    raw.to_owned()
}

/// Sanitizes transport error text returned by custom [`crate::Transport`] implementations.
///
/// Withholds the message whenever it exceeds length bounds, contains control characters,
/// URLs, percent-encoding, `Authorization`, Discord token shapes, or fragments of `token`.
#[must_use]
pub fn sanitize_transport_message(raw: &str, token: &str) -> String {
    if raw.is_empty() || raw.len() > 256 || raw.chars().any(char::is_control) {
        return "transport error (details withheld)".to_owned();
    }
    let decoded = percent_decode_lossy(raw);
    for candidate in [raw, decoded.as_str()] {
        let lower = candidate.to_ascii_lowercase();
        if lower.contains("http://")
            || lower.contains("https://")
            || lower.contains("ws://")
            || lower.contains("wss://")
            || lower.contains("authorization")
            || contains_token_fragment(candidate, token)
            || contains_discord_token_shape(candidate)
        {
            return "transport error (details withheld)".to_owned();
        }
    }
    if raw.contains('%') {
        return "transport error (details withheld)".to_owned();
    }
    raw.to_owned()
}

/// Produces a safe diagnostic for an unexpected Discord WebSocket gateway frame.
///
/// Never echoes raw untrusted WebSocket payload text so a hostile or misconfigured gateway
/// cannot reflect the bot token or inject terminal escape sequences into `discord:setup` output.
#[must_use]
pub fn sanitize_gateway_error(raw: &str, _token: &str) -> String {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(raw)
        && let Some(op) = value.get("op").and_then(serde_json::Value::as_i64)
    {
        return format!("unexpected gateway opcode {op}");
    }
    "unexpected gateway response (details withheld)".to_owned()
}

fn contains_token_fragment(haystack: &str, token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    if haystack.contains(token) {
        return true;
    }
    let hay_lower = haystack.to_ascii_lowercase();
    let tok_lower = token.to_ascii_lowercase();
    if hay_lower.contains(&tok_lower) {
        return true;
    }
    // Check dot-separated segments (Discord bot tokens have 3 dot-separated segments)
    // and sliding 8-byte windows for partial echoes.
    for segment in tok_lower.split('.') {
        if segment.len() >= 6 && hay_lower.contains(segment) {
            return true;
        }
    }
    let bytes = tok_lower.as_bytes();
    if bytes.len() >= 8 {
        for window in bytes.windows(8) {
            if let Ok(part) = std::str::from_utf8(window)
                && hay_lower.contains(part)
            {
                return true;
            }
        }
    }
    false
}

fn contains_discord_token_shape(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
        .any(is_discord_token_shape)
}

fn redact_discord_token_shapes(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if is_token_char(bytes[i]) {
            let start = i;
            while i < bytes.len() && is_token_char(bytes[i]) {
                i += 1;
            }
            let slice = &text[start..i];
            if is_discord_token_shape(slice) {
                out.push_str(REDACTED);
            } else {
                out.push_str(slice);
            }
        } else {
            // Advance one UTF-8 char
            if let Some(ch) = text[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        }
    }
    out
}

const fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

/// Detects standard Discord three-part bot token shapes:
/// `<base64url >= 18>.<base64url >= 4>.<base64url >= 16>`.
fn is_discord_token_shape(candidate: &str) -> bool {
    let mut parts = candidate.split('.');
    let (Some(p1), Some(p2), Some(p3), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    p1.len() >= 18
        && p2.len() >= 4
        && p3.len() >= 16
        && [p1, p2, p3].iter().all(|p| {
            p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
}

fn percent_encode_token(token: &str, uppercase: bool) -> String {
    let mut out = String::with_capacity(token.len());
    for byte in token.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else if uppercase {
            out.push_str(&format!("%{byte:02X}"));
        } else {
            out.push_str(&format!("%{byte:02x}"));
        }
    }
    out
}

fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
