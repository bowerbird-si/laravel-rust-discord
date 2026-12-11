//! Discord REST API client, endpoint validation, DM channel resolution, and response decoding.
//!
//! PHP: `NotificationChannels\Discord\Discord`.

use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};
use url::{Host, Url};

use crate::error::Error;
use crate::gateway::{
    GatewayEndpoint, GatewayIdentifyProperties, GatewayResolution, build_identify_payload,
    parse_gateway_hello, parse_gateway_ready,
};
use crate::message::DiscordMessage;
use crate::secret::{
    BotToken, WITHHELD_DESCRIPTION, contains_dot_segment, sanitize_peer_message, sanitize_transport_message,
};
use crate::snowflake::Snowflake;
use crate::transport::{GatewayTransport, HttpMethod, HttpRequest, HttpResponse, Transport, TransportError};
use crate::{API_BASE_URI, MAX_RESPONSE_BYTES};

/// Maximum `Retry-After` delay accepted when parsing rate-limit headers or JSON bodies (24 hours).
const MAX_PARSED_RETRY_AFTER_SECS: f64 = 86_400.0;

/// Validated Discord REST API base URI.
///
/// Permits `https://` to any host, or `http://` strictly on numeric loopback IP literals
/// (`127.0.0.0/8` or `::1`) for local mock servers. Rejects userinfo, query strings, fragments,
/// whitespace, control characters, and raw or percent-encoded `.`/`..` path segments.
/// [`fmt::Debug`] prints only scheme, host, and optional port.
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint {
    base_uri: String,
    safe_summary: String,
    is_default_discord: bool,
    is_loopback_http: bool,
}

impl Default for Endpoint {
    fn default() -> Self {
        Self {
            base_uri: API_BASE_URI.to_owned(),
            safe_summary: "https://discord.com".to_owned(),
            is_default_discord: true,
            is_loopback_http: false,
        }
    }
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Endpoint").field(&self.safe_summary).finish()
    }
}

impl Endpoint {
    /// Returns the default Discord REST API endpoint (`https://discord.com/api`).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses and validates a custom Discord API base URI, storing the canonical parsed URL
    /// without a trailing slash.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidEndpoint`] without echoing the URL if the URI is malformed,
    /// contains whitespace/control characters, userinfo, query/fragment, raw or percent-encoded
    /// `.`/`..` path segments, or uses a non-HTTPS scheme outside numeric loopback addresses.
    pub fn parse(raw: &str) -> Result<Self, Error> {
        if raw.is_empty() || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(Error::InvalidEndpoint(
                "it must not be empty or contain whitespace or control characters",
            ));
        }
        let Some((scheme_part, rest)) = raw.split_once("://") else {
            return Err(Error::InvalidEndpoint("it must include a `://` scheme separator"));
        };
        if scheme_part.is_empty() || rest.is_empty() || rest.starts_with('/') {
            return Err(Error::InvalidEndpoint("it is not a valid URL"));
        }
        if contains_dot_segment(raw) {
            return Err(Error::InvalidEndpoint(
                "it must not contain '.' or '..' path segments",
            ));
        }

        let trimmed = raw.trim_end_matches('/');
        let Ok(url) = Url::parse(trimmed) else {
            return Err(Error::InvalidEndpoint("it is not a valid URL"));
        };
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Error::InvalidEndpoint("it must not contain userinfo"));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(Error::InvalidEndpoint(
                "it must not contain a query string or fragment",
            ));
        }

        let (is_default_discord, is_loopback_http) = match url.scheme() {
            "https" => {
                if !url.has_host() {
                    return Err(Error::InvalidEndpoint("it must include a host"));
                }
                let is_discord = matches!(
                    url.host(),
                    Some(Host::Domain(domain)) if is_discord_rest_domain(domain)
                );
                (is_discord, false)
            }
            "http" => {
                let is_numeric_loopback = match url.host() {
                    Some(Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(Host::Ipv6(ip)) => ip.is_loopback(),
                    Some(Host::Domain(_)) | None => false,
                };
                if !is_numeric_loopback {
                    return Err(Error::InvalidEndpoint(
                        "plain http is only allowed on numeric loopback addresses (127.0.0.0/8 or ::1)",
                    ));
                }
                (false, true)
            }
            _ => {
                return Err(Error::InvalidEndpoint(
                    "scheme must be https (or http on numeric loopback)",
                ));
            }
        };

        let canonical = url.as_str().trim_end_matches('/').to_owned();
        let host_str = url.host_str().unwrap_or("");
        let safe_summary = match url.port() {
            Some(port) => format!("{}://{host_str}:{port}", url.scheme()),
            None => format!("{}://{host_str}", url.scheme()),
        };

        Ok(Self {
            base_uri: canonical,
            safe_summary,
            is_default_discord,
            is_loopback_http,
        })
    }

    /// Returns the canonical normalized base URI without a trailing slash.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.base_uri
    }

    /// Returns `true` if this endpoint targets `https://discord.com` or `discordapp.com`
    /// (including subdomains and a single trailing DNS root dot).
    #[must_use]
    pub const fn is_default_discord_host(&self) -> bool {
        self.is_default_discord
    }

    /// Returns `true` if this endpoint uses plain `http://` on a numeric loopback IP.
    #[must_use]
    pub const fn is_loopback_http(&self) -> bool {
        self.is_loopback_http
    }

    /// Verifies that an outbound `request_url` targets this exact endpoint (same scheme, host,
    /// port, base path prefix, no userinfo/query/fragment or raw/percent-encoded dot segments)
    /// and one of the known Discord REST paths (`channels/<snowflake>/messages`,
    /// `users/@me/channels`, or `gateway`).
    #[must_use]
    pub fn matches_request_url(&self, request_url: &str) -> bool {
        if request_url.is_empty()
            || request_url.chars().any(|c| c.is_whitespace() || c.is_control())
            || contains_dot_segment(request_url)
        {
            return false;
        }
        let Ok(base) = Url::parse(&self.base_uri) else {
            return false;
        };
        let Ok(req) = Url::parse(request_url) else {
            return false;
        };
        if !req.username().is_empty()
            || req.password().is_some()
            || req.query().is_some()
            || req.fragment().is_some()
        {
            return false;
        }
        if req.scheme() != base.scheme()
            || req.host() != base.host()
            || req.port_or_known_default() != base.port_or_known_default()
        {
            return false;
        }

        let base_path = base.path().trim_end_matches('/');
        let req_path = req.path();
        let Some(rest) = req_path.strip_prefix(base_path) else {
            return false;
        };
        let Some(relative) = rest.strip_prefix('/') else {
            return false;
        };

        is_allowed_discord_path(relative)
    }
}

fn is_discord_rest_domain(domain: &str) -> bool {
    let normalized = domain.strip_suffix('.').unwrap_or(domain);
    let lower = normalized.to_ascii_lowercase();
    lower == "discord.com"
        || lower.ends_with(".discord.com")
        || lower == "discordapp.com"
        || lower.ends_with(".discordapp.com")
}

/// Returns `true` when `raw_url` uses `http://` targeting a numeric IPv4/IPv6 loopback address.
#[must_use]
pub fn is_loopback_endpoint(raw_url: &str) -> bool {
    let Ok(url) = Url::parse(raw_url) else {
        return false;
    };
    if url.scheme() != "http" {
        return false;
    }
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(_)) | None => false,
    }
}

fn is_allowed_discord_path(relative: &str) -> bool {
    if relative == "users/@me/channels" || relative == "gateway" {
        return true;
    }
    let mut parts = relative.split('/');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some("channels"), Some(id), Some("messages"), None) if Snowflake::parse(id).is_ok()
    )
}

/// Framework-free Discord Bot REST API client.
///
/// PHP: `NotificationChannels\Discord\Discord`.
pub struct Client<T> {
    transport: T,
    token: Option<BotToken>,
    endpoint: Endpoint,
    default_gateway: GatewayEndpoint,
}

impl<T> fmt::Debug for Client<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("endpoint", &self.endpoint)
            .field("default_gateway", &self.default_gateway)
            .field("has_token", &self.token.is_some())
            .finish()
    }
}

impl<T: Transport> Client<T> {
    /// Creates a new Discord REST API client backed by `transport`.
    #[must_use]
    pub fn new(transport: T, token: Option<BotToken>) -> Self {
        Self {
            transport,
            token,
            endpoint: Endpoint::default(),
            default_gateway: GatewayEndpoint::default(),
        }
    }

    /// Configures a custom validated REST API base [`Endpoint`].
    #[must_use]
    pub fn with_endpoint(mut self, endpoint: Endpoint) -> Self {
        self.endpoint = endpoint;
        self
    }

    /// Configures a custom fallback [`GatewayEndpoint`] (defaults to `wss://gateway.discord.gg`).
    #[must_use]
    pub fn with_default_gateway(mut self, gateway: GatewayEndpoint) -> Self {
        self.default_gateway = gateway;
        self
    }

    /// Returns the configured REST API [`Endpoint`].
    #[must_use]
    pub const fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Returns the configured fallback [`GatewayEndpoint`].
    #[must_use]
    pub const fn default_gateway(&self) -> &GatewayEndpoint {
        &self.default_gateway
    }

    /// Returns `true` if a validated [`BotToken`] is configured on this client.
    #[must_use]
    pub const fn has_token(&self) -> bool {
        self.token.is_some()
    }

    /// Sends a [`DiscordMessage`] to a Discord channel (`POST /channels/{channel_id}/messages`).
    ///
    /// PHP: `Discord::send($channel, $data)`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingToken`] if no token is configured, [`Error::InvalidSnowflake`] if
    /// `channel_id` is not a valid Discord snowflake, or an HTTP/API/transport error on failure.
    pub async fn send(&self, channel_id: impl AsRef<str>, message: &DiscordMessage) -> Result<Value, Error> {
        self.send_raw(channel_id, &message.to_payload()).await
    }

    /// Sends a raw JSON payload object to a Discord channel (`POST /channels/{channel_id}/messages`).
    ///
    /// PHP: `Discord::send($channel, array $data)`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingToken`] if no token is configured, [`Error::InvalidSnowflake`] if
    /// `channel_id` is not a valid Discord snowflake, [`Error::Serialization`] if serialization
    /// fails, or an HTTP/API/transport error on failure.
    pub async fn send_raw(&self, channel_id: impl AsRef<str>, payload: &Value) -> Result<Value, Error> {
        let channel = Snowflake::parse(channel_id.as_ref())?;
        self.request_post(&format!("channels/{}/messages", channel.as_str()), payload)
            .await
    }

    /// Opens or retrieves a direct-message (DM) channel with a Discord user by their snowflake ID
    /// (`POST /users/@me/channels`) and returns the validated channel [`Snowflake`].
    ///
    /// PHP: `Discord::getPrivateChannel($userId)`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingToken`] if no token is configured, [`Error::InvalidSnowflake`] if
    /// `user_id` is not a valid Discord snowflake, [`Error::InvalidResponse`] if Discord's reply
    /// lacks a valid snowflake `"id"`, or an HTTP/API/transport error on failure.
    pub async fn get_private_channel(&self, user_id: impl AsRef<str>) -> Result<Snowflake, Error> {
        let user = Snowflake::parse(user_id.as_ref())?;
        let body = json!({ "recipient_id": user.as_str() });
        let response = self.request_post("users/@me/channels", &body).await?;
        let raw_id = response.get("id").and_then(Value::as_str).ok_or_else(|| {
            Error::InvalidResponse(
                "Discord private channel response did not include a string `id`".to_owned(),
            )
        })?;
        Snowflake::parse(raw_id).map_err(|_| {
            Error::InvalidResponse(
                "Discord private channel response contained an invalid snowflake `id`".to_owned(),
            )
        })
    }

    /// Fetches and validates the Discord WebSocket gateway URL via `GET /gateway`.
    ///
    /// Does not send the `Authorization` header (matching Discord's public `/gateway` endpoint and
    /// PHP's `SetupCommand::getGateway()`).
    ///
    /// # Errors
    ///
    /// Returns an HTTP/API/transport error or [`Error::InvalidGatewayEndpoint`] /
    /// [`Error::InvalidResponse`] if the endpoint cannot be fetched or fails validation.
    pub async fn get_gateway(&self) -> Result<GatewayEndpoint, Error> {
        let url = format!("{}/gateway", self.endpoint.as_str());
        let request = HttpRequest {
            method: HttpMethod::Get,
            url,
            headers: vec![("Accept".to_owned(), "application/json".to_owned())],
            body: Vec::new(),
        };
        let token_str = self.token.as_ref().map_or("", BotToken::expose_secret);
        let response = self
            .transport
            .send(request)
            .await
            .map_err(|err| map_transport_error(err, token_str))?;
        let json = decode_response(&response, token_str)?;
        decode_gateway_url(&json, &self.endpoint)
    }

    /// Fetches the gateway URL via [`Self::get_gateway`], falling back to the configured default
    /// gateway endpoint (`wss://gateway.discord.gg`) when discovery fails.
    ///
    /// PHP: `SetupCommand::getGateway()`.
    pub async fn get_gateway_or_default(&self) -> GatewayResolution {
        match self.get_gateway().await {
            Ok(endpoint) => GatewayResolution {
                endpoint,
                used_fallback: false,
            },
            Err(_) => GatewayResolution {
                endpoint: self.default_gateway.clone(),
                used_fallback: true,
            },
        }
    }

    /// Performs the Discord Gateway v10 `Hello -> Identify -> READY` handshake used by
    /// `discord:setup`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingToken`] if no token is configured, [`Error::Communication`] if
    /// connecting or exchanging frames fails, or [`Error::Gateway`] if the gateway does not send
    /// OP 10 (`Hello`) followed by OP 0 (`READY`) (for example closing with `4004`).
    pub async fn identify_gateway<G: GatewayTransport>(
        &self,
        gateway_transport: &G,
        properties: &GatewayIdentifyProperties,
    ) -> Result<GatewayResolution, Error> {
        let token = self.token.as_ref().ok_or(Error::MissingToken)?;
        let resolution = self.get_gateway_or_default().await;
        self.identify_gateway_at(gateway_transport, &resolution.endpoint, properties, token)
            .await?;
        Ok(resolution)
    }

    /// Runs the Discord Gateway v10 `Hello -> Identify -> READY` handshake against a specific
    /// validated [`GatewayEndpoint`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingToken`] if no token is configured, [`Error::Communication`] on
    /// transport failure, or [`Error::Gateway`] if `Hello` or `READY` is not observed.
    pub async fn identify_at<G: GatewayTransport>(
        &self,
        gateway_transport: &G,
        gateway_endpoint: &GatewayEndpoint,
        properties: &GatewayIdentifyProperties,
    ) -> Result<(), Error> {
        let token = self.token.as_ref().ok_or(Error::MissingToken)?;
        self.identify_gateway_at(gateway_transport, gateway_endpoint, properties, token)
            .await
    }

    async fn identify_gateway_at<G: GatewayTransport>(
        &self,
        gateway_transport: &G,
        gateway_endpoint: &GatewayEndpoint,
        properties: &GatewayIdentifyProperties,
        token: &BotToken,
    ) -> Result<(), Error> {
        let outbound = build_identify_payload(token, properties)?;
        let exchange = gateway_transport
            .identify_handshake(gateway_endpoint, outbound)
            .await
            .map_err(|err| map_transport_error(err, token.expose_secret()))?;
        parse_gateway_hello(&exchange.hello_frame, token)?;
        let response_frame = exchange
            .response_frame
            .ok_or_else(|| Error::Gateway("gateway closed before confirming READY".to_owned()))?;
        parse_gateway_ready(&response_frame, token)
    }

    async fn request_post(&self, relative_path: &str, payload: &Value) -> Result<Value, Error> {
        let token = self.token.as_ref().ok_or(Error::MissingToken)?;
        let body = serde_json::to_vec(payload).map_err(|err| Error::Serialization(err.to_string()))?;
        let url = format!(
            "{}/{}",
            self.endpoint.as_str(),
            relative_path.trim_start_matches('/')
        );
        let request = HttpRequest {
            method: HttpMethod::Post,
            url,
            headers: vec![
                (
                    "Authorization".to_owned(),
                    format!("Bot {}", token.expose_secret()),
                ),
                ("Content-Type".to_owned(), "application/json".to_owned()),
                ("Accept".to_owned(), "application/json".to_owned()),
            ],
            body,
        };
        let response = self
            .transport
            .send(request)
            .await
            .map_err(|err| map_transport_error(err, token.expose_secret()))?;
        decode_response(&response, token.expose_secret())
    }
}

fn map_transport_error(err: TransportError, token: &str) -> Error {
    match err {
        TransportError::ResponseTooLarge { limit } => Error::ResponseTooLarge { limit },
        TransportError::GatewayClose { code } => match code {
            Some(c) => Error::Gateway(format!("gateway closed connection with code {c}")),
            None => Error::Gateway("gateway closed connection before READY".to_owned()),
        },
        TransportError::Timeout(msg) | TransportError::Connect(msg) => {
            Error::Communication(sanitize_transport_message(&msg, token))
        }
    }
}

/// Decodes a Discord REST API [`HttpResponse`] fail-closed, redacting `token` from peer errors.
///
/// - Rejects bodies larger than [`MAX_RESPONSE_BYTES`] with [`Error::ResponseTooLarge`].
/// - Rejects 3xx redirect responses with [`Error::Communication`].
/// - Maps non-2xx statuses through [`decode_http_error`].
/// - Requires 2xx responses to be valid JSON objects.
/// - Inspects `"code"` when present: `0` (or `"0"` / `0.0` / `null`) succeeds; positive integers,
///   positive integral floats, and positive decimal integer strings within `i64` map to
///   [`Error::Api`]; malformed, negative, fractional, or out-of-range `"code"` values fail closed
///   with [`Error::InvalidResponse`].
///
/// # Errors
///
/// Returns the matching [`Error`] variant for oversized, redirected, HTTP error, API error, or
/// malformed responses.
pub fn decode_response(response: &HttpResponse, token: &str) -> Result<Value, Error> {
    if response.body.len() > MAX_RESPONSE_BYTES {
        return Err(Error::ResponseTooLarge {
            limit: MAX_RESPONSE_BYTES,
        });
    }

    if (300..400).contains(&response.status) {
        return Err(Error::Communication(
            "unexpected redirect response rejected".to_owned(),
        ));
    }

    if !(200..300).contains(&response.status) {
        return Err(decode_http_error(response, token));
    }

    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|_| Error::InvalidResponse("response body was not valid JSON".to_owned()))?;
    let Some(obj) = value.as_object() else {
        return Err(Error::InvalidResponse(
            "response body was not a JSON object".to_owned(),
        ));
    };

    if obj.contains_key("code") {
        #[derive(serde::Deserialize)]
        struct RawCodeEnvelope<'a> {
            #[serde(borrow)]
            code: Option<&'a serde_json::value::RawValue>,
        }
        let raw_env: RawCodeEnvelope<'_> = serde_json::from_slice(&response.body)
            .map_err(|_| Error::InvalidResponse("response body was not valid JSON".to_owned()))?;
        if let Some(raw_code) = raw_env.code
            && let Some(code) = parse_raw_api_error_code(raw_code.get())?
        {
            let message = obj
                .get("message")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map_or_else(
                    || WITHHELD_DESCRIPTION.to_owned(),
                    |raw| sanitize_peer_message(raw, token),
                );
            return Err(Error::Api { code, message });
        }
    }

    Ok(value)
}

/// Parses the raw JSON token of the optional `"code"` field of a 2xx Discord JSON object using
/// exact decimal arithmetic (never lossy `f64` conversion).
fn parse_raw_api_error_code(raw: &str) -> Result<Option<i64>, Error> {
    let trimmed = raw.trim();
    if trimmed == "null" {
        return Ok(None);
    }
    if trimmed.starts_with('"') {
        let s: String = serde_json::from_str(trimmed).map_err(|_| {
            Error::InvalidResponse("Discord response contained an invalid string `code` field".to_owned())
        })?;
        let inner = s.trim();
        if inner.is_empty() || !inner.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::InvalidResponse(
                "Discord response contained a non-integer string `code` field".to_owned(),
            ));
        }
        let parsed = inner.parse::<i64>().map_err(|_| {
            Error::InvalidResponse(
                "Discord response contained an out-of-range string `code` field".to_owned(),
            )
        })?;
        return Ok((parsed > 0).then_some(parsed));
    }
    if trimmed.starts_with(|c: char| c == '-' || c.is_ascii_digit()) {
        return parse_exact_json_number_code(trimmed);
    }
    Err(Error::InvalidResponse(
        "Discord response contained an invalid `code` field".to_owned(),
    ))
}

fn parse_exact_json_number_code(raw: &str) -> Result<Option<i64>, Error> {
    let (negative, rest) = match raw.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, raw),
    };

    let (mantissa, exp_part) = match rest.find(['e', 'E']) {
        Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
        None => (rest, None),
    };

    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((i, f)) => (i, f),
        None => (mantissa, ""),
    };

    if int_part.is_empty()
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Error::InvalidResponse(
            "Discord response contained an invalid numeric `code` field".to_owned(),
        ));
    }

    let mut all_digits = String::with_capacity(int_part.len() + frac_part.len());
    all_digits.push_str(int_part);
    all_digits.push_str(frac_part);

    let trimmed_leading = all_digits.trim_start_matches('0');
    if trimmed_leading.is_empty() {
        return Ok(None);
    }

    if negative {
        return Err(Error::InvalidResponse(
            "Discord response contained a negative `code` field".to_owned(),
        ));
    }

    let sig_digits = trimmed_leading.trim_end_matches('0');
    let trailing_zeros = (trimmed_leading.len() - sig_digits.len()) as i128;
    let frac_len = frac_part.len() as i128;

    let exp: i128 = match exp_part {
        None => 0,
        Some(e_str) => {
            let (exp_neg, exp_digits) = if let Some(r) = e_str.strip_prefix('-') {
                (true, r)
            } else if let Some(r) = e_str.strip_prefix('+') {
                (false, r)
            } else {
                (false, e_str)
            };
            if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Error::InvalidResponse(
                    "Discord response contained an invalid numeric `code` field".to_owned(),
                ));
            }
            match exp_digits.parse::<i128>() {
                Ok(val) => {
                    if exp_neg {
                        -val
                    } else {
                        val
                    }
                }
                Err(_) => {
                    return Err(Error::InvalidResponse(if exp_neg {
                        "Discord response contained a fractional `code` field".to_owned()
                    } else {
                        "Discord response contained an out-of-range `code` field".to_owned()
                    }));
                }
            }
        }
    };

    let shift = exp - frac_len + trailing_zeros;
    if shift < 0 {
        return Err(Error::InvalidResponse(
            "Discord response contained a fractional `code` field".to_owned(),
        ));
    }
    if (sig_digits.len() as i128) + shift > 19 {
        return Err(Error::InvalidResponse(
            "Discord response contained an out-of-range `code` field".to_owned(),
        ));
    }

    let mut acc: i64 = 0;
    for b in sig_digits.bytes() {
        acc = acc
            .checked_mul(10)
            .and_then(|v| v.checked_add(i64::from(b - b'0')))
            .ok_or_else(|| {
                Error::InvalidResponse("Discord response contained an out-of-range `code` field".to_owned())
            })?;
    }
    for _ in 0..shift {
        acc = acc.checked_mul(10).ok_or_else(|| {
            Error::InvalidResponse("Discord response contained an out-of-range `code` field".to_owned())
        })?;
    }

    Ok(Some(acc))
}

/// Builds a sanitized [`Error::Http`] from a non-2xx [`HttpResponse`].
///
/// Enforces [`MAX_RESPONSE_BYTES`] before JSON parsing so direct callers cannot be forced to
/// parse oversized untrusted payloads.
///
/// PHP: `CouldNotSendNotification::serviceRespondedWithAnHttpError()`.
#[must_use]
pub fn decode_http_error(response: &HttpResponse, token: &str) -> Error {
    if response.body.len() > MAX_RESPONSE_BYTES {
        return Error::Http {
            status: response.status,
            message: None,
            api_code: None,
            retry_after: parse_retry_after(&response.headers, None),
        };
    }

    let parsed = serde_json::from_slice::<Value>(&response.body).ok();
    let obj = parsed.as_ref().and_then(Value::as_object);

    let message = obj
        .and_then(|map| map.get("message"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|raw| sanitize_peer_message(raw, token));

    let api_code = obj.and_then(|map| map.get("code")).and_then(Value::as_i64);
    let retry_after = parse_retry_after(&response.headers, parsed.as_ref());

    Error::Http {
        status: response.status,
        message,
        api_code,
        retry_after,
    }
}

/// Extracts and validates the `"url"` field from a `GET /gateway` JSON response.
///
/// # Errors
///
/// Returns [`Error::InvalidResponse`] if `"url"` is missing or empty, or
/// [`Error::InvalidGatewayEndpoint`] if the URL fails validation against `api_endpoint`.
pub fn decode_gateway_url(json: &Value, api_endpoint: &Endpoint) -> Result<GatewayEndpoint, Error> {
    let raw = json
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            Error::InvalidResponse("gateway response did not include a string `url`".to_owned())
        })?;
    GatewayEndpoint::parse_discovered(raw, api_endpoint)
}

/// Parses an optional rate-limit delay from HTTP `Retry-After` headers or a JSON `retry_after`
/// field (seconds as integer or float). Returns `None` for negative, NaN, infinite, or
/// unreasonably large values.
#[must_use]
pub fn parse_retry_after(headers: &[(String, String)], body: Option<&Value>) -> Option<Duration> {
    if let Some(secs) = body
        .and_then(|v| v.get("retry_after"))
        .and_then(Value::as_f64)
        .and_then(bounded_secs_to_duration)
    {
        return Some(secs);
    }

    for (name, value) in headers {
        if name.eq_ignore_ascii_case("retry-after")
            && let Ok(secs) = value.trim().parse::<f64>()
            && let Some(duration) = bounded_secs_to_duration(secs)
        {
            return Some(duration);
        }
    }

    None
}

fn bounded_secs_to_duration(secs: f64) -> Option<Duration> {
    if !secs.is_finite() || secs < 0.0 || secs > MAX_PARSED_RETRY_AFTER_SECS {
        return None;
    }
    Duration::try_from_secs_f64(secs).ok()
}
