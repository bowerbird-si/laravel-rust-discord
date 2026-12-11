//! HTTP and WebSocket transport abstractions for the framework-free Discord client.

use std::fmt;

use url::Url;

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
/// [`fmt::Debug`] omits header values (including `Authorization`) and body bytes so credentials
/// can never leak into logs or test failure diagnostics.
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
        let safe_url = summarize_url(&self.url);
        let header_names: Vec<&str> = self.headers.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &safe_url)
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

/// A transport-level error returned before an HTTP response or WebSocket frame is received.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TransportError {
    /// The request or handshake timed out.
    #[error("{0}")]
    Timeout(String),
    /// Connection, TLS, redirect, or stream I/O failed.
    #[error("{0}")]
    Connect(String),
}

/// Carries HTTP requests to the Discord REST API.
pub trait Transport: Send + Sync {
    /// Executes an outbound [`HttpRequest`] and returns its [`HttpResponse`].
    fn send(&self, request: HttpRequest)
    -> impl Future<Output = Result<HttpResponse, TransportError>> + Send;
}

/// Carries the single-shot WebSocket exchange used by `discord:setup` to identify a bot.
///
/// Implementations connect to `endpoint`, send `outbound_text` as a WebSocket text frame,
/// read the first response text frame (bounded to [`crate::MAX_GATEWAY_FRAME_BYTES`]), and
/// close the socket.
pub trait GatewayTransport: Send + Sync {
    /// Connects to `endpoint`, sends `outbound_text`, and returns the gateway's reply text frame.
    fn exchange(
        &self,
        endpoint: &GatewayEndpoint,
        outbound_text: String,
    ) -> impl Future<Output = Result<String, TransportError>> + Send;
}

fn summarize_url(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(url) => {
            let host = url.host_str().unwrap_or("");
            match url.port() {
                Some(port) => format!("{}://{host}:{port}{}", url.scheme(), url.path()),
                None => format!("{}://{host}{}", url.scheme(), url.path()),
            }
        }
        Err(_) => "<invalid-url>".to_owned(),
    }
}
