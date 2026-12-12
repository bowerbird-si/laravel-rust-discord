//! Dedicated `reqwest` REST transport and optional pure-Rust RFC 6455 gateway transport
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
                return Err(TransportError::ResponseTooLarge {
                    limit: MAX_RESPONSE_BYTES,
                });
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

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use laravel_rust_discord_core::{
        GatewayEndpoint, GatewayExchange, GatewayTransport, MAX_GATEWAY_FRAME_BYTES, TransportError,
    };
    use rustls::pki_types::ServerName;
    use serde_json::Value;
    use sha1::{Digest, Sha1};
    use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
    use tokio::net::TcpStream;
    use tokio_rustls::TlsConnector;
    use url::Url;
    use zeroize::Zeroizing;

    /// RFC 6455 GUID appended to `Sec-WebSocket-Key` when computing `Sec-WebSocket-Accept`.
    const WS_ACCEPT_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

    /// Maximum HTTP/1.1 WebSocket upgrade response header block size (8 KiB).
    const MAX_HANDSHAKE_HEADER_BYTES: usize = 8 * 1024;

    /// Maximum control frames or non-READY heartbeat frames processed before aborting.
    const MAX_INTERMEDIATE_FRAMES: usize = 8;

    trait WsIo: AsyncRead + AsyncWrite + Send + Unpin {}
    impl<T: AsyncRead + AsyncWrite + Send + Unpin> WsIo for T {}

    /// Minimal, zero-logging RFC 6455 WebSocket [`GatewayTransport`] backed by `tokio` and `rustls`.
    ///
    /// Enabled by the optional `gateway` Cargo feature. Performs the Discord Gateway v10
    /// `Hello (op 10) -> Identify (op 2) -> READY (op 0)` lifecycle without emitting any frame
    /// payload bytes or close reasons to `log` or `tracing`. Enforces connect and total operation
    /// timeouts, TLS certificate verification using `webpki-roots` on `wss://`, no-redirect HTTP
    /// 101 handshakes, and [`MAX_GATEWAY_FRAME_BYTES`] message/frame limits.
    #[derive(Debug, Clone)]
    pub struct WebSocketGatewayTransport {
        timeout: Duration,
        connect_timeout: Duration,
    }

    impl WebSocketGatewayTransport {
        /// Creates a new WebSocket gateway transport with the given operation and connect timeouts.
        #[must_use]
        pub const fn new(timeout: Duration, connect_timeout: Duration) -> Self {
            Self {
                timeout,
                connect_timeout,
            }
        }

        async fn run_handshake(
            &self,
            endpoint: &GatewayEndpoint,
            identify_text: Zeroizing<String>,
        ) -> Result<GatewayExchange, TransportError> {
            let connect_uri = endpoint.v10_connect_uri();
            let url = Url::parse(&connect_uri)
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

            let dial_host = host.trim_start_matches('[').trim_end_matches(']');
            let tcp = tokio::time::timeout(self.connect_timeout, TcpStream::connect((dial_host, port)))
                .await
                .map_err(|_| TransportError::Timeout("gateway TCP connect timed out".to_owned()))?
                .map_err(|_| TransportError::Connect("connection to Discord gateway failed".to_owned()))?;

            let io: Box<dyn WsIo> = if secure {
                let tls = wrap_tls(tcp, dial_host, self.connect_timeout).await?;
                Box::new(tls)
            } else {
                Box::new(tcp)
            };

            let mut stream = BufReader::new(io);
            perform_http_upgrade(&mut stream, &url, &host, port, secure).await?;

            // Step 1: Read initial OP 10 Hello frame and validate heartbeat_interval BEFORE sending credentials.
            let hello_frame = read_next_text_frame(&mut stream).await?;
            let hello_parsed = serde_json::from_str::<Value>(&hello_frame).ok();
            let is_hello = hello_parsed
                .as_ref()
                .and_then(|v| v.get("op"))
                .and_then(Value::as_i64)
                == Some(10);
            let heartbeat_interval_ms = hello_parsed
                .as_ref()
                .and_then(|v| v.get("d"))
                .and_then(|d| d.get("heartbeat_interval"))
                .and_then(Value::as_u64)
                .filter(|ms| (1..=600_000).contains(ms));
            let Some(heartbeat_interval_ms) = is_hello.then_some(heartbeat_interval_ms).flatten() else {
                let _ = write_masked_close(&mut stream, 1000).await;
                return Ok(GatewayExchange {
                    hello_frame,
                    response_frame: None,
                });
            };

            // Step 2: Send masked OP 2 Identify frame (zero logging, zeroized buffer).
            write_masked_frame(&mut stream, 0x1, identify_text.as_bytes()).await?;

            // Step 3: Wait for post-Identify response while servicing OP 1 heartbeat requests and
            // periodic heartbeat ticks within the overall timeout deadline.
            let mut last_seq: Option<u64> = None;
            let mut heartbeat_timer = tokio::time::interval(Duration::from_millis(heartbeat_interval_ms));
            heartbeat_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            heartbeat_timer.tick().await;

            for _ in 0..=MAX_INTERMEDIATE_FRAMES {
                let readable = tokio::select! {
                    res = stream.fill_buf() => {
                        let buf = res.map_err(|_| {
                            TransportError::Connect(
                                "Discord gateway closed the connection before replying".to_owned(),
                            )
                        })?;
                        if buf.is_empty() {
                            return Err(TransportError::Connect(
                                "Discord gateway closed the connection without replying".to_owned(),
                            ));
                        }
                        true
                    }
                    _ = heartbeat_timer.tick() => false,
                };
                if !readable {
                    write_heartbeat_frame(&mut stream, last_seq).await?;
                    continue;
                }
                let frame = read_next_text_frame(&mut stream).await?;
                let parsed = serde_json::from_str::<Value>(&frame).ok();
                if let Some(s) = parsed.as_ref().and_then(|v| v.get("s")).and_then(Value::as_u64) {
                    last_seq = Some(s);
                }
                let op = parsed.as_ref().and_then(|v| v.get("op")).and_then(Value::as_i64);
                if op == Some(1) {
                    write_heartbeat_frame(&mut stream, last_seq).await?;
                    continue;
                }
                if op == Some(11) {
                    continue;
                }
                let _ = write_masked_close(&mut stream, 1000).await;
                return Ok(GatewayExchange {
                    hello_frame,
                    response_frame: Some(frame),
                });
            }

            let _ = write_masked_close(&mut stream, 1000).await;
            Err(TransportError::Connect(
                "gateway sent too many control frames before replying".to_owned(),
            ))
        }
    }

    impl GatewayTransport for WebSocketGatewayTransport {
        async fn identify_handshake(
            &self,
            endpoint: &GatewayEndpoint,
            identify_text: Zeroizing<String>,
        ) -> Result<GatewayExchange, TransportError> {
            tokio::time::timeout(self.timeout, self.run_handshake(endpoint, identify_text))
                .await
                .map_err(|_| TransportError::Timeout("gateway identify timed out".to_owned()))?
        }
    }

    async fn perform_http_upgrade<S: AsyncRead + AsyncWrite + Unpin>(
        stream: &mut BufReader<S>,
        url: &Url,
        host: &str,
        port: u16,
        secure: bool,
    ) -> Result<(), TransportError> {
        let mut key_raw = [0u8; 16];
        getrandom::fill(&mut key_raw)
            .map_err(|_| TransportError::Connect("Discord gateway WebSocket error".to_owned()))?;
        let ws_key = BASE64_STANDARD.encode(key_raw);

        let default_port = if secure { 443 } else { 80 };
        let host_header = if port == default_port {
            host.to_owned()
        } else {
            format!("{host}:{port}")
        };
        let path = if url.path().is_empty() { "/" } else { url.path() };
        let target = match url.query() {
            Some(q) => format!("{path}?{q}"),
            None => path.to_owned(),
        };

        let request = format!(
            "GET {target} HTTP/1.1\r\n\
             Host: {host_header}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {ws_key}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .get_mut()
            .write_all(request.as_bytes())
            .await
            .map_err(|_| TransportError::Connect("connection to Discord gateway failed".to_owned()))?;
        stream
            .get_mut()
            .flush()
            .await
            .map_err(|_| TransportError::Connect("connection to Discord gateway failed".to_owned()))?;

        read_http_upgrade_response(stream, &ws_key).await
    }

    async fn read_http_upgrade_response<S: AsyncRead + Unpin>(
        stream: &mut BufReader<S>,
        ws_key: &str,
    ) -> Result<(), TransportError> {
        let header_bytes = read_http_header_block(stream).await?;
        let header_str = std::str::from_utf8(&header_bytes)
            .map_err(|_| TransportError::Connect("Discord gateway WebSocket error".to_owned()))?;

        let mut lines = header_str.split("\r\n");
        let status_line = lines
            .next()
            .ok_or_else(|| TransportError::Connect("Discord gateway WebSocket error".to_owned()))?;
        let status_code = parse_http_status(status_line)?;
        if (300..400).contains(&status_code) {
            return Err(TransportError::Connect(
                "unexpected gateway redirect rejected".to_owned(),
            ));
        }
        if status_code != 101 {
            return Err(TransportError::Connect(
                "Discord gateway WebSocket error".to_owned(),
            ));
        }

        let mut has_upgrade = false;
        let mut has_connection = false;
        let mut accept_header: Option<&str> = None;

        for line in lines {
            if line.is_empty() {
                break;
            }
            let Some((name, value)) = line.split_once(':') else {
                return Err(TransportError::Connect(
                    "Discord gateway WebSocket error".to_owned(),
                ));
            };
            let name = name.trim();
            let value = value.trim();
            if name.eq_ignore_ascii_case("sec-websocket-extensions")
                || name.eq_ignore_ascii_case("sec-websocket-protocol")
            {
                // Client offered no extensions or subprotocols; reject unsolicited selections (RFC 6455 §4.1).
                return Err(TransportError::Connect(
                    "Discord gateway WebSocket error".to_owned(),
                ));
            } else if name.eq_ignore_ascii_case("upgrade") && value.eq_ignore_ascii_case("websocket") {
                has_upgrade = true;
            } else if name.eq_ignore_ascii_case("connection")
                && value
                    .split(',')
                    .any(|tok| tok.trim().eq_ignore_ascii_case("upgrade"))
            {
                has_connection = true;
            } else if name.eq_ignore_ascii_case("sec-websocket-accept") {
                if accept_header.is_some() {
                    return Err(TransportError::Connect(
                        "Discord gateway WebSocket error".to_owned(),
                    ));
                }
                accept_header = Some(value);
            }
        }

        let mut sha1 = Sha1::new();
        sha1.update(ws_key.as_bytes());
        sha1.update(WS_ACCEPT_GUID.as_bytes());
        let expected_accept = BASE64_STANDARD.encode(sha1.finalize());

        if !has_upgrade || !has_connection || accept_header != Some(expected_accept.as_str()) {
            return Err(TransportError::Connect(
                "Discord gateway WebSocket error".to_owned(),
            ));
        }

        Ok(())
    }

    /// Drives the gateway parsers over a finite in-memory peer response.
    #[cfg(fuzzing)]
    pub(crate) async fn fuzz_gateway_wire(data: &[u8]) {
        // RFC 6455's sample key makes valid upgrade responses reproducible in the corpus.
        let mut response = BufReader::new(tokio::io::join(data, tokio::io::sink()));
        if read_http_upgrade_response(&mut response, "dGhlIHNhbXBsZSBub25jZQ==")
            .await
            .is_ok()
        {
            let _ = read_next_text_frame(&mut response).await;
        }

        // Exercise frame decoding independently of whether the input has an HTTP header.
        let mut frames = BufReader::new(tokio::io::join(data, tokio::io::sink()));
        let _ = read_next_text_frame(&mut frames).await;
    }

    async fn read_http_header_block<S: AsyncRead + Unpin>(
        stream: &mut BufReader<S>,
    ) -> Result<Vec<u8>, TransportError> {
        let mut buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        while buf.len() < MAX_HANDSHAKE_HEADER_BYTES {
            let n = stream
                .read(&mut byte)
                .await
                .map_err(|_| TransportError::Connect("connection to Discord gateway failed".to_owned()))?;
            if n == 0 {
                return Err(TransportError::Connect(
                    "Discord gateway closed the connection before replying".to_owned(),
                ));
            }
            buf.push(byte[0]);
            if buf.ends_with(b"\r\n\r\n") {
                return Ok(buf);
            }
        }
        Err(TransportError::Connect(
            "gateway frame exceeded size limit".to_owned(),
        ))
    }

    fn parse_http_status(status_line: &str) -> Result<u16, TransportError> {
        let mut parts = status_line.split_whitespace();
        let version = parts.next().unwrap_or("");
        let code_str = parts.next().unwrap_or("");
        if !version.starts_with("HTTP/1.") {
            return Err(TransportError::Connect(
                "Discord gateway WebSocket error".to_owned(),
            ));
        }
        code_str
            .parse::<u16>()
            .map_err(|_| TransportError::Connect("Discord gateway WebSocket error".to_owned()))
    }

    /// Reads the next complete RFC 6455 Text message (handling fragmentation and Ping/Pong).
    async fn read_next_text_frame<S: AsyncRead + AsyncWrite + Unpin>(
        stream: &mut BufReader<S>,
    ) -> Result<String, TransportError> {
        let mut message_buf = Vec::new();
        let mut in_text_message = false;
        let mut control_count = 0usize;

        loop {
            let (fin, opcode, payload) = read_raw_frame(stream).await?;
            match opcode {
                0x1 => {
                    if in_text_message {
                        return Err(TransportError::Connect(
                            "Discord gateway WebSocket error".to_owned(),
                        ));
                    }
                    if payload.len() > MAX_GATEWAY_FRAME_BYTES {
                        return Err(TransportError::Connect(
                            "gateway frame exceeded size limit".to_owned(),
                        ));
                    }
                    message_buf.extend_from_slice(&payload);
                    if fin {
                        return String::from_utf8(message_buf).map_err(|_| {
                            TransportError::Connect("Discord gateway WebSocket error".to_owned())
                        });
                    }
                    in_text_message = true;
                }
                0x0 => {
                    if !in_text_message {
                        return Err(TransportError::Connect(
                            "Discord gateway WebSocket error".to_owned(),
                        ));
                    }
                    if message_buf.len().saturating_add(payload.len()) > MAX_GATEWAY_FRAME_BYTES {
                        return Err(TransportError::Connect(
                            "gateway frame exceeded size limit".to_owned(),
                        ));
                    }
                    message_buf.extend_from_slice(&payload);
                    if fin {
                        return String::from_utf8(message_buf).map_err(|_| {
                            TransportError::Connect("Discord gateway WebSocket error".to_owned())
                        });
                    }
                }
                0x9 => {
                    // Ping control frame (must be unfragmented, <= 125 bytes per RFC 6455)
                    control_count += 1;
                    if !fin || payload.len() > 125 || control_count > MAX_INTERMEDIATE_FRAMES {
                        return Err(TransportError::Connect(
                            "gateway sent too many control frames before replying".to_owned(),
                        ));
                    }
                    write_masked_frame(stream, 0xA, &payload).await?;
                }
                0xA => {
                    // Pong control frame
                    control_count += 1;
                    if !fin || payload.len() > 125 || control_count > MAX_INTERMEDIATE_FRAMES {
                        return Err(TransportError::Connect(
                            "gateway sent too many control frames before replying".to_owned(),
                        ));
                    }
                }
                0x8 => {
                    // Close frame: extract only the 2-byte close code, NEVER untrusted close reason text
                    let code = if payload.len() >= 2 {
                        Some(u16::from_be_bytes([payload[0], payload[1]]))
                    } else {
                        None
                    };
                    return Err(TransportError::GatewayClose { code });
                }
                _ => {
                    return Err(TransportError::Connect(
                        "Discord gateway sent an unexpected non-text frame".to_owned(),
                    ));
                }
            }
        }
    }

    async fn read_raw_frame<S: AsyncRead + Unpin>(
        stream: &mut BufReader<S>,
    ) -> Result<(bool, u8, Vec<u8>), TransportError> {
        let mut header = [0u8; 2];
        stream.read_exact(&mut header).await.map_err(|_| {
            TransportError::Connect("Discord gateway closed the connection before replying".to_owned())
        })?;

        let fin = (header[0] & 0x80) != 0;
        let rsv = header[0] & 0x70;
        let opcode = header[0] & 0x0F;
        let masked = (header[1] & 0x80) != 0;
        let len_code = header[1] & 0x7F;

        // Reject reserved bits or masked server->client frames (RFC 6455 section 5.1/5.2).
        if rsv != 0 || masked {
            return Err(TransportError::Connect(
                "Discord gateway WebSocket error".to_owned(),
            ));
        }

        let payload_len: usize = match len_code {
            0..=125 => usize::from(len_code),
            126 => {
                let mut ext = [0u8; 2];
                stream.read_exact(&mut ext).await.map_err(|_| {
                    TransportError::Connect(
                        "Discord gateway closed the connection before replying".to_owned(),
                    )
                })?;
                let raw = u16::from_be_bytes(ext);
                // RFC 6455 §5.2 requires minimal-length encoding.
                if raw < 126 {
                    return Err(TransportError::Connect(
                        "Discord gateway WebSocket error".to_owned(),
                    ));
                }
                usize::from(raw)
            }
            127 => {
                let mut ext = [0u8; 8];
                stream.read_exact(&mut ext).await.map_err(|_| {
                    TransportError::Connect(
                        "Discord gateway closed the connection before replying".to_owned(),
                    )
                })?;
                let raw = u64::from_be_bytes(ext);
                // RFC 6455 §5.2: MSB must be 0 and length must be > 65535.
                if (raw & (1u64 << 63)) != 0 || raw <= u64::from(u16::MAX) {
                    return Err(TransportError::Connect(
                        "Discord gateway WebSocket error".to_owned(),
                    ));
                }
                if raw > MAX_GATEWAY_FRAME_BYTES as u64 {
                    return Err(TransportError::Connect(
                        "gateway frame exceeded size limit".to_owned(),
                    ));
                }
                usize::try_from(raw)
                    .map_err(|_| TransportError::Connect("gateway frame exceeded size limit".to_owned()))?
            }
            _ => unreachable!(),
        };

        if payload_len > MAX_GATEWAY_FRAME_BYTES {
            return Err(TransportError::Connect(
                "gateway frame exceeded size limit".to_owned(),
            ));
        }

        let mut payload = vec![0u8; payload_len];
        stream.read_exact(&mut payload).await.map_err(|_| {
            TransportError::Connect("Discord gateway closed the connection before replying".to_owned())
        })?;

        Ok((fin, opcode, payload))
    }

    async fn write_masked_frame<S: AsyncRead + AsyncWrite + Unpin>(
        stream: &mut BufReader<S>,
        opcode: u8,
        payload: &[u8],
    ) -> Result<(), TransportError> {
        let mut mask = [0u8; 4];
        getrandom::fill(&mut mask)
            .map_err(|_| TransportError::Connect("Discord gateway WebSocket error".to_owned()))?;

        let mut frame = Zeroizing::new(Vec::with_capacity(14 + payload.len()));
        frame.push(0x80 | (opcode & 0x0F));

        let len = payload.len();
        if len <= 125 {
            frame.push(0x80 | (len as u8));
        } else if let Ok(len16) = u16::try_from(len) {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&len16.to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }

        frame.extend_from_slice(&mask);
        for (idx, &byte) in payload.iter().enumerate() {
            frame.push(byte ^ mask[idx & 3]);
        }

        stream
            .get_mut()
            .write_all(&frame)
            .await
            .map_err(|_| TransportError::Connect("connection to Discord gateway failed".to_owned()))?;
        stream
            .get_mut()
            .flush()
            .await
            .map_err(|_| TransportError::Connect("connection to Discord gateway failed".to_owned()))?;
        Ok(())
    }

    async fn write_masked_close<S: AsyncRead + AsyncWrite + Unpin>(
        stream: &mut BufReader<S>,
        code: u16,
    ) -> Result<(), TransportError> {
        write_masked_frame(stream, 0x8, &code.to_be_bytes()).await
    }

    async fn write_heartbeat_frame<S: AsyncRead + AsyncWrite + Unpin>(
        stream: &mut BufReader<S>,
        last_seq: Option<u64>,
    ) -> Result<(), TransportError> {
        let payload = match last_seq {
            Some(seq) => format!(r#"{{"op":1,"d":{seq}}}"#),
            None => r#"{"op":1,"d":null}"#.to_owned(),
        };
        write_masked_frame(stream, 0x1, payload.as_bytes()).await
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
}

#[cfg(feature = "gateway")]
pub use ws::WebSocketGatewayTransport;

#[cfg(all(feature = "gateway", fuzzing))]
pub(crate) use ws::fuzz_gateway_wire;
