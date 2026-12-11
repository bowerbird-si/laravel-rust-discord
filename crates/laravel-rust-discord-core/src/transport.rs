//! HTTP and WebSocket transport abstractions for the framework-free Discord client.

use std::fmt;

use url::Url;
use zeroize::Zeroizing;

use crate::gateway::GatewayEndpoint;

/// HTTP verb used by Discord REST API requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum HttpMethod {
    /// HTTP `GET` (used for `GET /gateway`).
    Get,
    /// HTTP `POST` (used for sending messages and creating DM channels).
    Post,
}

impl HttpMethod {
    /// Returns the uppercase HTTP method name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
        }
    }
}

/// An outbound HTTP request to the Discord REST API.
///
/// [`fmt::Debug`] prints only the request origin (`scheme://host[:port]`), header names, and
/// body byte length—never custom base paths, query strings, `Authorization` values, or body bytes.
#[derive(Clone)]
pub struct HttpRequest {
    /// HTTP verb (`GET` or `POST`).
    pub method: HttpMethod,
    /// Fully qualified request URL built from a validated [`crate::Endpoint`].
    pub url: String,
    /// Outbound HTTP headers `(name, value)`.
    pub headers: Vec<(String, String)>,
    /// UTF-8 JSON request body bytes (empty for `GET`).
    pub body: Vec<u8>,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let safe_origin = summarize_origin(&self.url);
        let header_names: Vec<&str> = self.headers.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("origin", &safe_origin)
            .field("header_names", &header_names)
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

/// An HTTP response returned by a [`Transport`].
///
/// [`fmt::Debug`] reports only status code and byte/header counts, never body bytes or header values.
#[derive(Clone)]
pub struct HttpResponse {
    /// HTTP status code (for example `200`, `404`, `429`).
    pub status: u16,
    /// Response headers `(name, value)`.
    pub headers: Vec<(String, String)>,
    /// Raw response body bytes.
    pub body: Vec<u8>,
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("header_count", &self.headers.len())
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

/// Frames observed during a Discord Gateway v10 `Hello -> Identify -> READY` handshake.
///
/// [`fmt::Debug`] prints only frame lengths, never untrusted peer text.
#[derive(Clone)]
pub struct GatewayExchange {
    /// Initial frame sent by the gateway upon connect (expected to be OP 10 `Hello`).
    pub hello_frame: String,
    /// Post-Identify frame received after sending OP 2 `Identify` (expected to be OP 0 `READY`),
    /// or `None` if the handshake aborted before sending Identify.
    pub response_frame: Option<String>,
}

impl fmt::Debug for GatewayExchange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GatewayExchange")
            .field("hello_bytes", &self.hello_frame.len())
            .field("response_bytes", &self.response_frame.as_ref().map(String::len))
            .finish()
    }
}

/// A transport-level error returned before a valid HTTP response or gateway frame is received.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TransportError {
    /// The request or handshake timed out.
    #[error("{0}")]
    Timeout(String),
    /// Connection, TLS, redirect, or stream I/O failed.
    #[error("{0}")]
    Connect(String),
    /// The HTTP response body exceeded the configured byte limit while streaming.
    #[error("Discord response exceeded the {limit}-byte limit.")]
    ResponseTooLarge {
        /// The byte limit that was exceeded.
        limit: usize,
    },
    /// The Discord WebSocket gateway closed the connection (for example close code `4004`
    /// Authentication Failed). Never includes untrusted peer close reason text.
    #[error("{}", format_gateway_close(*code))]
    GatewayClose {
        /// Optional RFC 6455 / Discord gateway close code.
        code: Option<u16>,
    },
}

fn format_gateway_close(code: Option<u16>) -> String {
    match code {
        Some(c) => format!("Discord gateway closed the connection with code {c}"),
        None => "Discord gateway closed the connection".to_owned(),
    }
}

/// Carries HTTP requests to the Discord REST API.
pub trait Transport: Send + Sync {
    /// Executes an outbound [`HttpRequest`] and returns its [`HttpResponse`].
    fn send(&self, request: HttpRequest)
    -> impl Future<Output = Result<HttpResponse, TransportError>> + Send;
}

/// Carries the Discord Gateway v10 `Hello -> Identify -> READY` WebSocket handshake used by
/// `discord:setup`.
///
/// Implementations MUST:
/// 1. Connect to `endpoint` (with `?v=10&encoding=json` when no query is present);
/// 2. Read the initial server text frame (`hello_frame`, bounded to [`crate::MAX_GATEWAY_FRAME_BYTES`]);
/// 3. Send `identify_text` ONLY after validating `hello_frame` is OP 10 (`Hello`), without
///    logging `identify_text` or any payload bytes;
/// 4. Read the post-Identify dispatch/error frame (or return [`TransportError::GatewayClose`] if
///    the gateway rejects authentication with a close frame such as `4004`) and close the socket.
pub trait GatewayTransport: Send + Sync {
    /// Connects to `endpoint`, reads `Hello`, sends `identify_text`, and returns the gateway's
    /// observed frames.
    fn identify_handshake(
        &self,
        endpoint: &GatewayEndpoint,
        identify_text: Zeroizing<String>,
    ) -> impl Future<Output = Result<GatewayExchange, TransportError>> + Send;
}

fn summarize_origin(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(url) => {
            let host = url.host_str().unwrap_or("");
            match url.port() {
                Some(port) => format!("{}://{host}:{port}", url.scheme()),
                None => format!("{}://{host}", url.scheme()),
            }
        }
        Err(_) => "<invalid-url>".to_owned(),
    }
}
