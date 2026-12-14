//! Discord WebSocket gateway endpoint validation, Gateway v10 OP 2 Identify payload construction,
//! OP 10 Hello and OP 0 READY decoding, and OAuth2 invite URL builder.
//!
//! PHP: `NotificationChannels\Discord\Commands\SetupCommand`.

use std::fmt;

use serde_json::Value;
use url::{Host, Url};
use zeroize::Zeroizing;

use crate::client::Endpoint;
use crate::error::Error;
use crate::secret::{BotToken, contains_dot_segment, sanitize_gateway_error};
use crate::snowflake::Snowflake;
use crate::{DEFAULT_GATEWAY_URI, MAX_GATEWAY_FRAME_BYTES};

/// Validated Discord WebSocket gateway URI.
///
/// Permits `wss://` to any host, or `ws://` strictly on numeric loopback IP literals
/// (`127.0.0.0/8` or `::1`) for local mock gateway servers. Rejects userinfo, fragments,
/// whitespace, control characters, and raw or percent-encoded `.`/`..` path segments.
/// [`fmt::Debug`] prints only scheme, host, and optional port.
#[derive(Clone, PartialEq, Eq)]
pub struct GatewayEndpoint {
    uri: String,
    safe_summary: String,
    is_loopback_ws: bool,
}

impl Default for GatewayEndpoint {
    fn default() -> Self {
        Self {
            uri: DEFAULT_GATEWAY_URI.to_owned(),
            safe_summary: DEFAULT_GATEWAY_URI.to_owned(),
            is_loopback_ws: false,
        }
    }
}

impl fmt::Debug for GatewayEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("GatewayEndpoint")
            .field(&self.safe_summary)
            .finish()
    }
}

impl GatewayEndpoint {
    /// Returns the default Discord gateway endpoint (`wss://gateway.discord.gg`).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses and validates a WebSocket gateway URI.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidGatewayEndpoint`] without echoing the URL if the URI is malformed,
    /// contains whitespace/control characters, userinfo, fragments, raw or percent-encoded
    /// `.`/`..` path segments, or uses `ws://` outside numeric loopback addresses.
    pub fn parse(raw: &str) -> Result<Self, Error> {
        if raw.is_empty() || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(Error::InvalidGatewayEndpoint(
                "it must not be empty or contain whitespace or control characters",
            ));
        }
        let Some((scheme_part, rest)) = raw.split_once("://") else {
            return Err(Error::InvalidGatewayEndpoint(
                "it must include a `://` scheme separator",
            ));
        };
        if scheme_part.is_empty() || rest.is_empty() || rest.starts_with('/') {
            return Err(Error::InvalidGatewayEndpoint("it is not a valid URL"));
        }
        if contains_dot_segment(raw) {
            return Err(Error::InvalidGatewayEndpoint(
                "it must not contain '.' or '..' path segments",
            ));
        }

        let trimmed = raw.trim_end_matches('/');
        let Ok(url) = Url::parse(trimmed) else {
            return Err(Error::InvalidGatewayEndpoint("it is not a valid URL"));
        };
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Error::InvalidGatewayEndpoint("it must not contain userinfo"));
        }
        if url.fragment().is_some() {
            return Err(Error::InvalidGatewayEndpoint("it must not contain a fragment"));
        }
        if let Some(query) = url.query()
            && !query
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'=' | b'&' | b'_' | b'-' | b'.'))
        {
            return Err(Error::InvalidGatewayEndpoint(
                "query contains disallowed characters",
            ));
        }

        let is_loopback_ws = match url.scheme() {
            "wss" => {
                if !url.has_host() {
                    return Err(Error::InvalidGatewayEndpoint("it must include a host"));
                }
                false
            }
            "ws" => {
                let is_numeric_loopback = match url.host() {
                    Some(Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(Host::Ipv6(ip)) => ip.is_loopback(),
                    Some(Host::Domain(_)) | None => false,
                };
                if !is_numeric_loopback {
                    return Err(Error::InvalidGatewayEndpoint(
                        "plain ws is only allowed on numeric loopback addresses (127.0.0.0/8 or ::1)",
                    ));
                }
                true
            }
            _ => {
                return Err(Error::InvalidGatewayEndpoint(
                    "scheme must be wss (or ws on numeric loopback)",
                ));
            }
        };

        let canonical = canonicalize_ws_url(&url);
        let host_str = url.host_str().unwrap_or("");
        let safe_summary = match url.port() {
            Some(port) => format!("{}://{host_str}:{port}", url.scheme()),
            None => format!("{}://{host_str}", url.scheme()),
        };

        Ok(Self {
            uri: canonical,
            safe_summary,
            is_loopback_ws,
        })
    }

    /// Validates a gateway URL returned by `GET /gateway` against the configured REST `api_endpoint`.
    ///
    /// When `api_endpoint` targets Discord's production domains (`discord.com`, `*.discord.com`,
    /// `discordapp.com`, `*.discordapp.com`, including a single trailing DNS root dot), the
    /// discovered gateway MUST use `wss://` on `discord.gg` or `*.discord.gg` so an unexpected
    /// peer response cannot exfiltrate the bot token to a third-party host. Custom `https://` API
    /// endpoints require `wss://`; loopback `http://` API endpoints allow `ws://` or `wss://` on
    /// numeric loopback only.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidGatewayEndpoint`] if the URL is invalid or violates the host/scheme
    /// policy for `api_endpoint`.
    pub fn parse_discovered(raw: &str, api_endpoint: &Endpoint) -> Result<Self, Error> {
        let gw = Self::parse(raw)?;
        let Ok(url) = Url::parse(&gw.uri) else {
            return Err(Error::InvalidGatewayEndpoint("it is not a valid URL"));
        };

        if api_endpoint.is_default_discord_host() {
            if url.scheme() != "wss" {
                return Err(Error::InvalidGatewayEndpoint(
                    "discovered gateway for discord.com must use wss",
                ));
            }
            let allowed_host = matches!(
                url.host(),
                Some(Host::Domain(domain))
                    if is_discord_gg_domain(domain)
            );
            if !allowed_host {
                return Err(Error::InvalidGatewayEndpoint(
                    "discovered gateway host must be discord.gg or a subdomain of discord.gg",
                ));
            }
        } else if api_endpoint.is_loopback_http() {
            let is_numeric_loopback = matches!(
                url.host(),
                Some(Host::Ipv4(ip)) if ip.is_loopback()
            ) || matches!(
                url.host(),
                Some(Host::Ipv6(ip)) if ip.is_loopback()
            );
            if !is_numeric_loopback {
                return Err(Error::InvalidGatewayEndpoint(
                    "discovered gateway for a loopback API endpoint must also target numeric loopback",
                ));
            }
        } else if url.scheme() != "wss" {
            return Err(Error::InvalidGatewayEndpoint(
                "discovered gateway for an https API endpoint must use wss",
            ));
        }

        Ok(gw)
    }

    /// Returns the normalized canonical WebSocket gateway URI.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.uri
    }

    /// Returns the WebSocket URI with `v=10` and `encoding=json` enforced while preserving the
    /// configured path and any other query parameters.
    #[must_use]
    pub fn v10_connect_uri(&self) -> String {
        let Ok(mut url) = Url::parse(&self.uri) else {
            return self.uri.clone();
        };
        let preserved: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("v") && !k.eq_ignore_ascii_case("encoding"))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        {
            let mut pairs = url.query_pairs_mut();
            pairs.clear();
            for (k, v) in preserved {
                pairs.append_pair(&k, &v);
            }
            pairs.append_pair("v", "10");
            pairs.append_pair("encoding", "json");
        }
        url.into()
    }

    /// Returns a safe scheme+host(+port) summary suitable for logs, fakes, and console warnings.
    #[must_use]
    pub fn safe_summary(&self) -> &str {
        &self.safe_summary
    }

    /// Returns `true` if this gateway targets a cleartext `ws://` numeric loopback endpoint.
    #[must_use]
    pub const fn is_loopback_ws(&self) -> bool {
        self.is_loopback_ws
    }
}

fn is_discord_gg_domain(domain: &str) -> bool {
    let normalized = domain.strip_suffix('.').unwrap_or(domain);
    normalized.eq_ignore_ascii_case("discord.gg") || normalized.to_ascii_lowercase().ends_with(".discord.gg")
}

/// Result of resolving the Discord gateway URL (`GET /gateway` with fallback to default).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayResolution {
    /// The resolved, validated gateway endpoint.
    pub endpoint: GatewayEndpoint,
    /// `true` when `GET /gateway` failed or returned an unusable URL and the default was used.
    pub used_fallback: bool,
}

/// Client connection properties sent inside the Discord Gateway v10 OP 2 Identify payload.
///
/// Uses Discord Gateway v10 property names (`os`, `browser`, `device`) with `intents: 0`
/// (no privileged intents required to identify a notification bot).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayIdentifyProperties {
    /// Operating system name (`os`, for example `"linux"`).
    pub os: String,
    /// Client library name (`browser`).
    pub browser: String,
    /// Client device name (`device`).
    pub device: String,
}

impl Default for GatewayIdentifyProperties {
    fn default() -> Self {
        Self {
            os: std::env::consts::OS.to_owned(),
            browser: "laravel-rust-discord".to_owned(),
            device: "laravel-rust-discord".to_owned(),
        }
    }
}

impl GatewayIdentifyProperties {
    /// Creates custom gateway identify properties.
    #[must_use]
    pub fn new(os: impl Into<String>, browser: impl Into<String>, device: impl Into<String>) -> Self {
        Self {
            os: os.into(),
            browser: browser.into(),
            device: device.into(),
        }
    }
}

/// Builds the Discord Gateway v10 OP 2 Identify JSON frame in zeroizing memory.
///
/// Emits `op: 2`, `d.token`, `d.intents: 0`, and `d.properties` (`os`, `browser`, `device`)
/// per Discord's Gateway v10 specification.
///
/// # Errors
///
/// Returns [`Error::Serialization`] if JSON serialization fails.
pub fn build_identify_payload(
    token: &BotToken,
    properties: &GatewayIdentifyProperties,
) -> Result<Zeroizing<String>, Error> {
    #[derive(serde::Serialize)]
    struct IdentifyProps<'a> {
        os: &'a str,
        browser: &'a str,
        device: &'a str,
    }
    #[derive(serde::Serialize)]
    struct IdentifyData<'a> {
        token: &'a str,
        intents: u64,
        properties: IdentifyProps<'a>,
    }
    #[derive(serde::Serialize)]
    struct IdentifyFrame<'a> {
        op: u8,
        d: IdentifyData<'a>,
    }

    let frame = IdentifyFrame {
        op: 2,
        d: IdentifyData {
            token: token.expose_secret(),
            intents: 0,
            properties: IdentifyProps {
                os: &properties.os,
                browser: &properties.browser,
                device: &properties.device,
            },
        },
    };
    serde_json::to_string(&frame)
        .map(Zeroizing::new)
        .map_err(|err| Error::Serialization(err.to_string()))
}

/// Validates the initial Discord gateway frame, succeeding only on OP 10 (`Hello`) with a valid
/// positive `d.heartbeat_interval` (1..=600,000 ms).
///
/// Fails closed if the frame exceeds [`MAX_GATEWAY_FRAME_BYTES`], is not valid JSON, does not
/// contain `"op": 10`, or lacks a positive `d.heartbeat_interval`. Error diagnostics never echo
/// raw untrusted peer text.
///
/// # Errors
///
/// Returns [`Error::Gateway`] if the frame is oversized, malformed, carries an opcode other than
/// `10`, or omits a valid `heartbeat_interval`.
pub fn parse_gateway_hello(raw_frame: &str, token: &BotToken) -> Result<(), Error> {
    if raw_frame.len() > MAX_GATEWAY_FRAME_BYTES {
        return Err(Error::Gateway(format!(
            "gateway frame exceeded the {MAX_GATEWAY_FRAME_BYTES}-byte limit"
        )));
    }
    let parsed = serde_json::from_str::<Value>(raw_frame).ok();
    let op = parsed.as_ref().and_then(|v| v.get("op")).and_then(Value::as_i64);
    if op != Some(10) {
        return Err(Error::Gateway(sanitize_gateway_error(
            raw_frame,
            token.expose_secret(),
        )));
    }
    let valid_interval = parsed
        .as_ref()
        .and_then(|v| v.get("d"))
        .and_then(|d| d.get("heartbeat_interval"))
        .and_then(Value::as_u64)
        .is_some_and(|ms| (1..=600_000).contains(&ms));
    if !valid_interval {
        return Err(Error::Gateway(
            "gateway Hello frame missing valid heartbeat_interval".to_owned(),
        ));
    }
    Ok(())
}

/// Validates the post-Identify Discord gateway dispatch frame, succeeding only on OP 0 `READY`.
///
/// Fails closed if the frame exceeds [`MAX_GATEWAY_FRAME_BYTES`], is not valid JSON, carries
/// OP 9 (`Invalid Session`), or is any event other than `"op": 0, "t": "READY"`. Never echoes
/// raw untrusted peer text.
///
/// # Errors
///
/// Returns [`Error::Gateway`] unless the frame is a valid OP 0 `READY` dispatch.
pub fn parse_gateway_ready(raw_frame: &str, token: &BotToken) -> Result<(), Error> {
    if raw_frame.len() > MAX_GATEWAY_FRAME_BYTES {
        return Err(Error::Gateway(format!(
            "gateway frame exceeded the {MAX_GATEWAY_FRAME_BYTES}-byte limit"
        )));
    }
    let parsed = serde_json::from_str::<Value>(raw_frame).ok();
    let op = parsed.as_ref().and_then(|v| v.get("op")).and_then(Value::as_i64);
    let event_name = parsed.as_ref().and_then(|v| v.get("t")).and_then(Value::as_str);

    if op == Some(0) && event_name == Some("READY") {
        return Ok(());
    }
    if op == Some(9) {
        return Err(Error::Gateway(
            "gateway rejected identify (invalid session, op 9)".to_owned(),
        ));
    }
    Err(Error::Gateway(sanitize_gateway_error(
        raw_frame,
        token.expose_secret(),
    )))
}

/// Builds the Discord OAuth2 bot invite URL for a validated application [`Snowflake`] client ID.
///
/// PHP: `SetupCommand::handle()` invite link. The query starts with `?client_id=` and
/// appends the `scope` and `permissions` parameters with `&` separators.
///
/// ```
/// use laravel_rust_discord_core::{Snowflake, build_oauth_authorize_url};
///
/// let client_id = Snowflake::parse("987654321098765432")?;
/// assert_eq!(
///     build_oauth_authorize_url(&client_id),
///     "https://discord.com/oauth2/authorize?client_id=987654321098765432&scope=bot&permissions=0"
/// );
/// # Ok::<(), laravel_rust_discord_core::Error>(())
/// ```
#[must_use]
pub fn build_oauth_authorize_url(client_id: &Snowflake) -> String {
    format!(
        "https://discord.com/oauth2/authorize?client_id={}&scope=bot&permissions=0",
        client_id.as_str()
    )
}

fn canonicalize_ws_url(url: &Url) -> String {
    let mut s = url.as_str().to_owned();
    if url.query().is_none() && url.path() == "/" && s.ends_with('/') {
        s.pop();
    } else if url.query().is_none() {
        while s.ends_with('/') {
            s.pop();
        }
    }
    s
}
