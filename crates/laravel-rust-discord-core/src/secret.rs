//! Secret bot token wrapper and fail-closed redaction helpers.
//!
//! Discord authenticates REST requests with the `Authorization: Bot <token>` header and
//! gateway identify frames with `{"op":2,"d":{"token":"<token>",...}}`. This module validates
//! tokens before they reach any header or JSON frame, stores them in zeroizing memory, and
//! fails closed when sanitizing untrusted peer or transport diagnostics.

use std::fmt;

use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::MAX_GATEWAY_FRAME_BYTES;
use crate::error::Error;

/// Maximum accepted length of a Discord bot token in bytes.
const MAX_TOKEN_LEN: usize = 256;

/// Placeholder substituted whenever a bot token is redacted from a string.
pub const REDACTED: &str = "[redacted]";

/// Safe diagnostic used when a peer-supplied error message is unrecognized or contains
/// credential-like text.
pub const WITHHELD_DESCRIPTION: &str = "error description withheld";

/// Recognized harmless Discord REST API error descriptions preserved in `Error::Http` and
/// `Error::Api` when no token overlap or control characters are present.
///
/// Any peer message outside this explicit allowlist fails closed to [`WITHHELD_DESCRIPTION`]
/// so a hostile peer cannot exfiltrate split or encoded credentials through error diagnostics.
const ALLOWED_PEER_MESSAGES: &[&str] = &[
    "401: unauthorized",
    "404: not found",
    "405: method not allowed",
    "bad gateway",
    "bad request",
    "cannot execute action on a dm channel",
    "cannot execute action on a system message",
    "cannot send an empty message",
    "cannot send messages to this user",
    "forbidden",
    "gateway timeout",
    "internal server error",
    "invalid form body",
    "invalid oauth2 access token",
    "maximum number of components reached",
    "maximum number of embeds reached",
    "message content is too long",
    "missing access",
    "missing permissions",
    "not found",
    "service unavailable",
    "the resource is being rate limited.",
    "too many requests",
    "unauthorized",
    "unknown account",
    "unknown application",
    "unknown channel",
    "unknown guild",
    "unknown integration",
    "unknown member",
    "unknown message",
    "unknown role",
    "unknown user",
    "unknown webhook",
    "you are being rate limited.",
];

/// Recognized fixed local transport error diagnostics preserved by [`sanitize_transport_message`].
const ALLOWED_TRANSPORT_MESSAGES: &[&str] = &[
    "connection refused",
    "connection to discord failed",
    "connection to discord gateway failed",
    "disallowed discord gateway scheme",
    "discord gateway closed the connection before replying",
    "discord gateway closed the connection without replying",
    "discord gateway sent an unexpected non-text frame",
    "discord gateway websocket error",
    "failed configuring tls for gateway",
    "failed reading discord response body",
    "gateway frame exceeded size limit",
    "gateway identify timed out",
    "gateway sent too many control frames before replying",
    "gateway tcp connect timed out",
    "gateway tls handshake failed",
    "gateway tls handshake timed out",
    "gateway url missing host",
    "gateway url missing port",
    "http transport error",
    "invalid discord gateway url",
    "invalid gateway tls server name",
    "no no-proxy http client configured for loopback endpoint",
    "request timed out",
    "request url does not match the configured discord endpoint",
    "unexpected gateway redirect rejected",
    "unexpected redirect rejected",
    "unexpected transport failure",
    "unsupported http method for discord api",
];

/// A validated Discord bot token that redacts itself from [`fmt::Debug`] and zeroizes its
/// backing buffer on drop.
///
/// Intentionally implements neither [`fmt::Display`] nor `serde::Serialize` so it can never
/// leak into logs, formatted strings, or serialized notification summaries. Call
/// [`BotToken::expose_secret`] only when building an outbound HTTP header or gateway frame.
///
/// Equality compares token bytes using `subtle::ConstantTimeEq` (tokens of different lengths
/// return `false` immediately; byte contents of equal-length tokens are compared in constant time).
#[derive(Clone)]
pub struct BotToken(Zeroizing<String>);

impl BotToken {
    /// Validates and wraps a Discord bot token.
    ///
    /// Wraps the owned string in [`Zeroizing`] before validating so rejected inputs are also
    /// cleared on drop. Accepts non-empty ASCII tokens up to 256 bytes consisting only of
    /// letters, digits, `.`, `_`, `-`, `:`, and `=`. Rejects whitespace, control characters
    /// (preventing HTTP header injection), path separators (`/` or `\`), quotes, and `..`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingToken`] if the token is empty or whitespace-only, or
    /// [`Error::InvalidToken`] if it exceeds length limits or contains disallowed characters.
    pub fn new(raw: impl Into<String>) -> Result<Self, Error> {
        let token = Zeroizing::new(raw.into());
        validate_token(&token)?;
        Ok(Self(token))
    }

    /// Exposes the raw token string for outbound request construction.
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        self.0.as_str()
    }
}

impl PartialEq for BotToken {
    fn eq(&self, other: &Self) -> bool {
        bool::from(self.0.as_bytes().ct_eq(other.0.as_bytes()))
    }
}

impl Eq for BotToken {}

impl fmt::Debug for BotToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BotToken([redacted])")
    }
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

/// Redacts occurrences of `token` and any three-segment Discord bot token shape from `text`.
///
/// Fails closed to [`REDACTED`] whenever percent-bearing input decodes to text containing
/// `token` (in any percent-encoded spelling) or a three-segment Discord token shape.
#[must_use]
pub fn redact_token(text: &str, token: &str) -> String {
    if text.contains('%') {
        let decoded = percent_decode_lossy(text);
        if (!token.is_empty()
            && (decoded.contains(token)
                || decoded.to_ascii_lowercase().contains(&token.to_ascii_lowercase())))
            || contains_discord_token_shape(&decoded)
        {
            return REDACTED.to_owned();
        }
    }

    let mut out = redact_discord_token_shapes(text);
    if token.is_empty() {
        return out;
    }

    out = out.replace(token, REDACTED);
    if out.to_ascii_lowercase().contains(&token.to_ascii_lowercase()) {
        return REDACTED.to_owned();
    }
    out
}

/// Sanitizes an untrusted peer-supplied Discord error message fail-closed.
///
/// Preserves only recognized harmless Discord REST API descriptions (matched case-insensitively
/// against a fixed allowlist after verifying length bounds, printable ASCII/UTF-8 without
/// control characters, no `%` or URLs, no Discord token shapes, and no overlap with `token`).
/// Every unrecognized or suspicious peer string returns [`WITHHELD_DESCRIPTION`].
#[must_use]
pub fn sanitize_peer_message(raw: &str, token: &str) -> String {
    if raw.is_empty() || raw.len() > 256 || raw.chars().any(char::is_control) || raw.contains('%') {
        return WITHHELD_DESCRIPTION.to_owned();
    }

    let lower = raw.to_ascii_lowercase();
    if lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("ws://")
        || lower.contains("wss://")
        || lower.contains("authorization")
        || contains_discord_token_shape(raw)
        || contains_token_fragment(raw, token)
    {
        return WITHHELD_DESCRIPTION.to_owned();
    }

    if ALLOWED_PEER_MESSAGES.contains(&lower.as_str()) {
        raw.to_owned()
    } else {
        WITHHELD_DESCRIPTION.to_owned()
    }
}

/// Sanitizes transport error text returned by [`crate::Transport`] or [`crate::GatewayTransport`]
/// implementations fail-closed.
///
/// Preserves only recognized fixed local transport diagnostics (without credential overlap) and
/// replaces any other string with `"transport error (details withheld)"`.
#[must_use]
pub fn sanitize_transport_message(raw: &str, token: &str) -> String {
    if raw.is_empty() || raw.len() > 256 || raw.chars().any(char::is_control) || raw.contains('%') {
        return "transport error (details withheld)".to_owned();
    }
    let lower = raw.to_ascii_lowercase();
    if contains_token_fragment(raw, token) || contains_discord_token_shape(raw) {
        return "transport error (details withheld)".to_owned();
    }
    if ALLOWED_TRANSPORT_MESSAGES.contains(&lower.as_str()) {
        raw.to_owned()
    } else {
        "transport error (details withheld)".to_owned()
    }
}

/// Produces a safe diagnostic for an unexpected Discord WebSocket gateway frame.
///
/// Enforces [`MAX_GATEWAY_FRAME_BYTES`] before JSON parsing and never echoes raw untrusted
/// WebSocket payload text so a hostile or misconfigured gateway cannot reflect the bot token
/// or inject terminal escape sequences into `discord:setup` output.
#[must_use]
pub fn sanitize_gateway_error(raw: &str, _token: &str) -> String {
    if raw.len() > MAX_GATEWAY_FRAME_BYTES {
        return "unexpected gateway response (details withheld)".to_owned();
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(raw)
        && let Some(op) = value.get("op").and_then(serde_json::Value::as_i64)
    {
        return format!("unexpected gateway opcode {op}");
    }
    "unexpected gateway response (details withheld)".to_owned()
}

/// Returns `true` if `raw` contains any raw or percent-encoded `.` or `..` path segment
/// (splitting on `/` and `\`) in the path portion before URL normalization.
pub(crate) fn contains_dot_segment(raw: &str) -> bool {
    let after_scheme = raw.split_once("://").map_or(raw, |(_, rest)| rest);
    // Strip query and fragment before checking path segments.
    let before_qf = after_scheme.split(['?', '#']).next().unwrap_or(after_scheme);
    // Skip authority (`host[:port]`), inspect only path segments after first `/` or `\`.
    let Some(path_start) = before_qf.find(['/', '\\']) else {
        return false;
    };
    let path = &before_qf[path_start..];
    for seg in path.split(['/', '\\']) {
        if seg == "." || seg == ".." {
            return true;
        }
        if seg.contains('%') {
            let decoded = percent_decode_lossy(seg);
            if decoded == "." || decoded == ".." {
                return true;
            }
        }
    }
    false
}

fn contains_token_fragment(haystack: &str, token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    let hay_lower = haystack.to_ascii_lowercase();
    let tok_lower = token.to_ascii_lowercase();
    if hay_lower.contains(&tok_lower) {
        return true;
    }
    let hay_compact: String = hay_lower.chars().filter(char::is_ascii_alphanumeric).collect();
    let tok_compact: String = tok_lower.chars().filter(char::is_ascii_alphanumeric).collect();
    if tok_compact.len() >= 4 && hay_compact.contains(&tok_compact) {
        return true;
    }
    for segment in tok_lower.split('.') {
        if segment.len() >= 6 && hay_lower.contains(segment) {
            return true;
        }
    }
    let bytes = tok_lower.as_bytes();
    if bytes.len() >= 6 {
        for window in bytes.windows(6) {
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
        .any(has_discord_token_triplet)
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
            redact_token_run(&text[start..i], &mut out);
        } else if let Some(ch) = text[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

const fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

fn has_discord_token_triplet(run: &str) -> bool {
    let parts: Vec<&str> = run.split('.').collect();
    parts
        .windows(3)
        .any(|w| is_discord_token_triplet(w[0], w[1], w[2]))
}

fn redact_token_run(run: &str, out: &mut String) {
    if !has_discord_token_triplet(run) {
        out.push_str(run);
        return;
    }
    let parts: Vec<&str> = run.split('.').collect();
    let mut idx = 0;
    let mut first_emitted = true;
    while idx < parts.len() {
        if !first_emitted {
            out.push('.');
        }
        first_emitted = false;
        if idx + 2 < parts.len() && is_discord_token_triplet(parts[idx], parts[idx + 1], parts[idx + 2]) {
            out.push_str(REDACTED);
            idx += 3;
        } else {
            out.push_str(parts[idx]);
            idx += 1;
        }
    }
}

/// Detects standard Discord three-part bot token shapes:
/// `<base64url >= 18>.<base64url >= 4>.<base64url >= 16>`.
fn is_discord_token_triplet(p1: &str, p2: &str, p3: &str) -> bool {
    p1.len() >= 18
        && p2.len() >= 4
        && p3.len() >= 16
        && [p1, p2, p3].iter().all(|p| {
            p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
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
