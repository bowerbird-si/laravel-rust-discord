//! Dedicated `reqwest` REST transport and optional `tokio-tungstenite` gateway transport
//! for `laravel-rust-discord`.

use std::fmt;
use std::time::Duration;

use laravel::http::client::reqwest;
use laravel_rust_discord_core::{
    Endpoint, HttpMethod, HttpRequest, HttpResponse, MAX_RESPONSE_BYTES, Transport, TransportError,
    is_loopback_endpoint,
};

use crate::config::{ConfigError, DiscordConfig};

/// Carries Discord REST API requests on a dedicated `reqwest::Client` bound to one validated
/// [`Endpoint`].
///
/// Redirects and client-level retries are disabled so every attempt puts at most one request on
/// the wire and never forwards the `Authorization: Bot <token>` header to another host. Every
/// outbound [`HttpRequest::url`] is verified against the configured [`Endpoint`] before sending,
/// and requests to `http://` numeric loopback endpoints (`127.0.0.0/8` or `::1`) use a separate
/// `no_proxy()` client so ambient proxy variables cannot intercept cleartext local test traffic.
#[derive(Clone)]
pub struct DiscordTransport {
    endpoint: Endpoint,
    http: reqwest::Client,
    direct: Option<reqwest::Client>,
    timeout: Duration,
}

impl fmt::Debug for DiscordTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscordTransport")
            .field("endpoint", &self.endpoint)
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl DiscordTransport {
    /// Builds a transport bound to `endpoint` from [`DiscordConfig`].
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if building the underlying HTTP client fails.
    pub fn new(config: &DiscordConfig, endpoint: &Endpoint) -> Result<Self, ConfigError> {
        install_tls_provider();

        let build = |direct: bool| {
            let mut builder = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(*config.connect_timeout);
            if direct {
                builder = builder.no_proxy();
            }
            builder
                .build()
                .map_err(|_| ConfigError::new("could not build Discord HTTP client"))
        };

        let direct = is_loopback_endpoint(endpoint.as_str())
            .then(|| build(true))
            .transpose()?;
        let http = build(false)?;

        Ok(Self {
            endpoint: endpoint.clone(),
            http,
            direct,
            timeout: *config.timeout,
        })
    }

    async fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        if !self.endpoint.matches_request_url(&request.url) {
            return Err(TransportError::Connect(
                "request URL does not match the configured Discord endpoint".to_owned(),
            ));
        }

        let http = if is_loopback_endpoint(&request.url) {
            self.direct.as_ref().ok_or_else(|| {
                TransportError::Connect("no no-proxy HTTP client configured for loopback endpoint".to_owned())
            })?
        } else {
            &self.http
        };

        let mut req = match request.method {
            HttpMethod::Get => http.get(&request.url),
            HttpMethod::Post => http.post(&request.url),
            _ => {
                return Err(TransportError::Connect(
                    "unsupported HTTP method for Discord API".to_owned(),
                ));
            }
        };

        for (name, value) in &request.headers {
            req = req.header(name, value);
        }

        if matches!(request.method, HttpMethod::Post) {
            req = req.body(request.body);
        }

        let mut response = req.timeout(self.timeout).send().await.map_err(transport_error)?;

        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|val| (name.as_str().to_owned(), val.to_owned()))
            })
            .collect();

        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                body.resize(MAX_RESPONSE_BYTES + 1, 0);
                break;
            }
            body.extend_from_slice(&chunk);
        }

        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

/// Maps `reqwest::Error` into fixed local diagnostics so neither URLs nor peer strings leak.
fn transport_error(error: reqwest::Error) -> TransportError {
    if error.is_timeout() {
        TransportError::Timeout("request timed out".to_owned())
    } else if error.is_connect() {
        TransportError::Connect("connection to Discord failed".to_owned())
    } else if error.is_redirect() {
        TransportError::Connect("unexpected redirect rejected".to_owned())
    } else if error.is_body() || error.is_decode() {
        TransportError::Connect("failed reading Discord response body".to_owned())
    } else {
        TransportError::Connect("HTTP transport error".to_owned())
    }
}

fn install_tls_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        #[allow(deprecated, reason = "matches the TLS provider installed by laravel-rust")]
        let provider = rustls::crypto::ring::default_provider();
        let _ = provider.install_default();
    }
}

impl Transport for DiscordTransport {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        self.execute(request).await
    }
}

#[cfg(feature = "gateway")]
mod ws {
    use std::sync::Arc;
    use std::time::Duration;

    use futures_util::{SinkExt, StreamExt};
    use laravel_rust_discord_core::{
        GatewayEndpoint, GatewayTransport, MAX_GATEWAY_FRAME_BYTES, TransportError,
    };
    use rustls::pki_types::ServerName;
    use tokio::io::{AsyncRead, AsyncWrite};
    use tokio::net::TcpStream;
    use tokio_rustls::TlsConnector;
    use tokio_tungstenite::{
        client_async_with_config,
        tungstenite::{Error as WsError, Message, protocol::WebSocketConfig},
    };
    use url::Url;

    /// Maximum non-text control frames skipped before failing the gateway handshake.
    const MAX_CONTROL_FRAMES: usize = 8;

    trait WsIo: AsyncRead + AsyncWrite + Send + Unpin {}
    impl<T: AsyncRead + AsyncWrite + Send + Unpin> WsIo for T {}

    /// Live WebSocket [`GatewayTransport`] backed by `tokio-tungstenite` and `rustls`.
    ///
    /// Enabled by the optional `gateway` Cargo feature. Enforces connect and total operation
    /// timeouts, TLS certificate verification using `webpki-roots` on `wss://` endpoints,
    /// no-redirect handshakes, and [`MAX_GATEWAY_FRAME_BYTES`] frame/message limits.
    #[derive(Debug, Clone)]
    pub struct TungsteniteGatewayTransport {
        timeout: Duration,
        connect_timeout: Duration,
    }

    impl TungsteniteGatewayTransport {
        /// Creates a new WebSocket gateway transport with the given operation and connect timeouts.
        #[must_use]
        pub const fn new(timeout: Duration, connect_timeout: Duration) -> Self {
            Self {
                timeout,
                connect_timeout,
            }
        }

        async fn run_exchange(
            &self,
            endpoint: &GatewayEndpoint,
            outbound_text: String,
        ) -> Result<String, TransportError> {
            let url = Url::parse(endpoint.as_str())
                .map_err(|_| TransportError::Connect("invalid Discord gateway URL".to_owned()))?;
            let host = url
                .host_str()
                .ok_or_else(|| TransportError::Connect("gateway URL missing host".to_owned()))?
                .to_owned();
            let secure = match url.scheme() {
                "wss" => true,
                "ws" if endpoint.is_loopback_ws() => false,
                _ => {
                    return Err(TransportError::Connect(
                        "disallowed Discord gateway scheme".to_owned(),
                    ));
                }
            };
            let port = url
                .port_or_known_default()
                .ok_or_else(|| TransportError::Connect("gateway URL missing port".to_owned()))?;

            // Strip brackets for IPv6 literals when connecting via TcpStream::connect((host, port)).
            let dial_host = host.trim_start_matches('[').trim_end_matches(']');
            let tcp = tokio::time::timeout(self.connect_timeout, TcpStream::connect((dial_host, port)))
                .await
                .map_err(|_| TransportError::Timeout("gateway TCP connect timed out".to_owned()))?
                .map_err(|_| TransportError::Connect("connection to Discord gateway failed".to_owned()))?;

            let stream: Box<dyn WsIo> = if secure {
                let tls = wrap_tls(tcp, dial_host, self.connect_timeout).await?;
                Box::new(tls)
            } else {
                Box::new(tcp)
            };

            let ws_config = WebSocketConfig::default()
                .max_message_size(Some(MAX_GATEWAY_FRAME_BYTES))
                .max_frame_size(Some(MAX_GATEWAY_FRAME_BYTES));

            let (mut ws, _) = client_async_with_config(endpoint.as_str(), stream, Some(ws_config))
                .await
                .map_err(map_ws_error)?;

            ws.send(Message::Text(outbound_text.into()))
                .await
                .map_err(map_ws_error)?;

            let mut control_frames = 0usize;
            while let Some(item) = ws.next().await {
                let frame = item.map_err(map_ws_error)?;
                match frame {
                    Message::Text(text) => {
                        let _ = ws.close(None).await;
                        return Ok(text.to_string());
                    }
                    Message::Ping(payload) => {
                        control_frames += 1;
                        if control_frames > MAX_CONTROL_FRAMES {
                            return Err(TransportError::Connect(
                                "gateway sent too many control frames before replying".to_owned(),
                            ));
                        }
                        let _ = ws.send(Message::Pong(payload)).await;
                    }
                    Message::Pong(_) => {
                        control_frames += 1;
                        if control_frames > MAX_CONTROL_FRAMES {
                            return Err(TransportError::Connect(
                                "gateway sent too many control frames before replying".to_owned(),
                            ));
                        }
                    }
                    Message::Close(_) => {
                        return Err(TransportError::Connect(
                            "Discord gateway closed the connection before replying".to_owned(),
                        ));
                    }
                    Message::Binary(_) | Message::Frame(_) => {
                        return Err(TransportError::Connect(
                            "Discord gateway sent an unexpected non-text frame".to_owned(),
                        ));
                    }
                }
            }

            Err(TransportError::Connect(
                "Discord gateway closed the connection without replying".to_owned(),
            ))
        }
    }

    impl GatewayTransport for TungsteniteGatewayTransport {
        async fn exchange(
            &self,
            endpoint: &GatewayEndpoint,
            outbound_text: String,
        ) -> Result<String, TransportError> {
            tokio::time::timeout(self.timeout, self.run_exchange(endpoint, outbound_text))
                .await
                .map_err(|_| TransportError::Timeout("gateway identify timed out".to_owned()))?
        }
    }

    async fn wrap_tls(
        stream: TcpStream,
        host: &str,
        connect_timeout: Duration,
    ) -> Result<tokio_rustls::client::TlsStream<TcpStream>, TransportError> {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

        #[allow(deprecated, reason = "matches the TLS provider installed by laravel-rust")]
        let provider = rustls::crypto::ring::default_provider();
        let tls_config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|_| TransportError::Connect("failed configuring TLS for gateway".to_owned()))?
            .with_root_certificates(roots)
            .with_no_client_auth();

        let server_name = ServerName::try_from(host.to_owned())
            .map_err(|_| TransportError::Connect("invalid gateway TLS server name".to_owned()))?;

        let connector = TlsConnector::from(Arc::new(tls_config));
        tokio::time::timeout(connect_timeout, connector.connect(server_name, stream))
            .await
            .map_err(|_| TransportError::Timeout("gateway TLS handshake timed out".to_owned()))?
            .map_err(|_| TransportError::Connect("gateway TLS handshake failed".to_owned()))
    }

    fn map_ws_error(err: WsError) -> TransportError {
        match err {
            WsError::Http(reply) if reply.status().is_redirection() => {
                TransportError::Connect("unexpected gateway redirect rejected".to_owned())
            }
            WsError::Capacity(_) => TransportError::Connect("gateway frame exceeded size limit".to_owned()),
            _ => TransportError::Connect("Discord gateway WebSocket error".to_owned()),
        }
    }
}

#[cfg(feature = "gateway")]
pub use ws::TungsteniteGatewayTransport;
