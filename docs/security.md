# Security

Trust boundaries, bot token protection, snowflake and endpoint validation, and application responsibilities for `laravel-rust-discord`.

## Reporting vulnerabilities

Report security issues privately through GitHub private vulnerability reporting as described in the [security policy](../SECURITY.md). Do not open public issues for suspected vulnerabilities.

## What the package enforces

### Bot token confidentiality

- `BotToken::new` wraps the owned token string in `zeroize::Zeroizing<String>` before validating characters and length (1–256 bytes, ASCII letters, digits, `.`, `_`, `-`, `:`, `=`; rejects whitespace, control characters, slashes, quotes, and `..`), so rejected token values are also cleared on drop. Note that the raw `Option<String>` stored on `DiscordConfig` lives in standard heap memory until converted into `BotToken`.
- `BotToken` implements neither `Display` nor `serde::Serialize`, formats `Debug` as `BotToken([redacted])`, and compares equal-length token bytes with `subtle::ConstantTimeEq` (tokens of different lengths return `false` immediately).
- `DiscordConfig` reads `DISCORD_BOT_TOKEN` and `DISCORD_TOKEN` through a raw string env reader so typed-config parse errors cannot echo credentials. `Debug` on `DiscordConfig`, `Discord`, `Client`, `Endpoint`, `GatewayEndpoint`, `HttpRequest`, `HttpResponse`, and `RecordedGatewayIdentify` omits tokens, custom URL paths, query strings, header values, and request/response bodies.
- `WebSocketGatewayTransport` (behind the optional `gateway` feature) is a minimal RFC 6455 client that does not emit frame payloads or close reasons to `log` or `tracing`, preventing trace-level logging from disclosing the OP 2 Identify token.
- `sanitize_peer_message` preserves only an explicit case-insensitive allowlist of recognized harmless Discord REST error descriptions (after checking length bounds, control characters, `%`, URLs, token shapes, and token overlap), failing closed to `error description withheld` for all other peer text. `sanitize_transport_message` similarly preserves only fixed local diagnostic strings. `sanitize_gateway_error` enforces `MAX_GATEWAY_FRAME_BYTES` before JSON parsing and emits only integer opcodes or a withheld diagnostic. `redact_token` fails closed to `[redacted]` on percent-encoded token spellings.

### Snowflake validation

- Channel IDs, user IDs, and OAuth application client IDs are validated by `Snowflake::parse` (`1..=20` ASCII decimal digits parsing to a non-zero `u64`) before reaching `/channels/{id}/messages`, `{"recipient_id": ...}`, or `https://discord.com/oauth2/authorize?client_id=...`.
- `Snowflake` validates on `serde::Deserialize` as well as construction, preventing invalid IDs from entering through queued notification payloads.

### Endpoint, gateway, and transport isolation

- `Endpoint::parse`, `Endpoint::matches_request_url`, and `GatewayEndpoint::parse` require `https://` / `wss://` outside numeric loopback IP literals (`127.0.0.0/8` and `::1`), and reject userinfo, fragments, raw and percent-encoded `.`/`..` path segments, whitespace, and control characters before URL normalization.
- `DiscordTransport` uses a dedicated `reqwest::Client` with redirects disabled (`Policy::none()`), retries disabled (`retry::never()`), and a separate `no_proxy()` client for `http://` numeric loopback endpoints so ambient proxy variables cannot intercept cleartext local test traffic.
- Every outbound request URL is verified against `Endpoint::matches_request_url`, restricting paths strictly to `channels/<snowflake>/messages`, `users/@me/channels`, and `gateway`.
- HTTP `3xx` redirect responses are rejected so `Authorization: Bot <token>` is never forwarded to another host.
- `GET /gateway` never sends the `Authorization` header. When `DISCORD_BASE_URI` targets `discord.com` or `discordapp.com` (including subdomains and a trailing DNS root dot), discovered gateway URLs are restricted to `wss://` on `discord.gg` or `*.discord.gg`.
- `discord:setup` reads OP 10 (`Hello`) before sending OP 2 (`Identify`) and requires OP 0 (`READY`), rejecting authentication close codes (such as `4004`), OP 9 (`Invalid Session`), and timeouts.
- HTTP response bodies fail closed at the streaming boundary with `TransportError::ResponseTooLarge` above `MAX_RESPONSE_BYTES` (1 MiB), `decode_http_error` checks `MAX_RESPONSE_BYTES` before JSON parsing, and 2xx JSON responses with malformed or out-of-range `"code"` fields fail closed with `Error::InvalidResponse`.
- WebSocket gateway upgrade headers are capped at 8 KiB, frames and reassembled messages are capped at `MAX_GATEWAY_FRAME_BYTES` (64 KiB), intermediate control/heartbeat frames are capped at 8, TLS certificates are verified against `webpki-roots`, and connect, TLS handshake, and frame exchange run under explicit timeouts.

### HTTP interactions

- With the optional `interactions` feature, the middleware checks for one ASCII value per signature
  header. The verifier parses fixed-width hexadecimal keys and signatures and uses
  `ed25519-dalek`'s `verify_strict` over the timestamp as received followed by the raw body bytes.
- The verifier rejects timestamps more than five minutes in the past or future by default. Keep the
  server clock synchronized and make side-effecting handlers idempotent for deliveries within the
  window.
- The middleware checks the body size hint before reading and enforces a 256 KiB default limit
  while reading frames. It answers PING only after verification and rejects malformed JSON and
  duplicate keys. Other authenticated JSON objects reach the handler with their body bytes intact.

See [HTTP interactions](interactions.md) for route setup and response codes.

### Testing fake guard

- `testing::fake()` refuses to install outside `APP_ENV=testing`, and a poisoned fake state lock fails closed rather than falling through to live network transports.

## What your application must still do

- **Keep secrets out of message bodies and embeds:** Message content, embeds, and components are sent to Discord and recorded in `DiscordFake` during tests. Never embed credentials or sensitive personal data in notification payloads.
- **Control mention and Markdown injection:** Untrusted user text interpolated into `DiscordMessage::body` can trigger `@everyone`, `@here`, or role mentions unless your bot permissions or Discord `allowed_mentions` settings restrict them.
- **Protect custom transports:** If you implement `Transport` or `GatewayTransport` directly on `laravel-rust-discord-core`, your implementation receives the `Authorization` header and OP 2 Identify frame and must not log them.

See the full internal [threat model](../design/threat-model.md) for assets and threat analysis.
