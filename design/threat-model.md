# Discord threat model

This package sends notifications through the Discord Bot REST API (`https://discord.com/api/...`)
and performs a one-time Discord Gateway v10 `Hello -> Identify -> READY` handshake
(`wss://gateway.discord.gg/?v=10&encoding=json`) via the `discord:setup` console command (backed
by a zero-logging RFC 6455 `WebSocketGatewayTransport` under the optional `gateway` Cargo feature).
Its primary secret is the Discord bot token, sent in the `Authorization: Bot <token>` HTTP header
and in the OP 2 Identify WebSocket frame. Its untrusted inputs are HTTP and WebSocket replies from
network peers, user-supplied message content and snowflake identifiers, and environment
configuration values.

## Trust boundaries

- **The bot token** comes from `DISCORD_BOT_TOKEN` (fallback `DISCORD_TOKEN`) or `BotToken::new`.
  Anyone holding the token can send messages and open DM channels as the bot.
- **The REST API endpoint** (`https://discord.com/api` by default) is a network peer reached over
  HTTPS, or plain HTTP strictly on numeric loopback (`127.0.0.0/8` or `::1`) for local mock
  servers. Its responses (status codes, headers, JSON and non-JSON bodies) are untrusted bytes.
- **The WebSocket gateway endpoint** (`wss://gateway.discord.gg` by default) is a network peer
  reached over WSS, or plain WS strictly on numeric loopback (`127.0.0.0/8` or `::1`) for local
  mock servers. Discovered URLs returned by `GET /gateway` are untrusted peer output.
- **Application inputs** supply channel IDs, user IDs, OAuth client IDs, message body text, embeds,
  and components.
- **The environment** supplies `DISCORD_BOT_TOKEN`, `DISCORD_TOKEN`, `DISCORD_BASE_URI`,
  `DISCORD_GATEWAY_URL`, `DISCORD_TIMEOUT`, `DISCORD_CONNECT_TIMEOUT`, and ambient proxy variables.

## Assets

| Asset | Who may see it |
| --- | --- |
| Bot token | Only the validated Discord REST API endpoint over TLS (or numeric loopback `http://` without proxies), the validated Discord WebSocket gateway during `discord:setup` after OP 10 `Hello`, and a caller-supplied custom `Transport` or `GatewayTransport`. Never logs (including trace logs), errors, `Debug`, `Display`, `laravel::notification::fake()` summaries, or `DiscordFake` records. |
| Channel IDs, user IDs, and message payloads | Discord and the application's notification pipeline (encrypted when queued by Laravel for Rust). |

## Controls

### Bot token handling and redaction

- `BotToken::new` wraps the owned string in `zeroize::Zeroizing<String>` before validating length
  (`1..=256` bytes) and allowed characters (ASCII letters, digits, `.`, `_`, `-`, `:`, `=`; rejects
  whitespace, control characters, slashes, quotes, and `..`), clearing rejected inputs on drop as
  well. `DiscordConfig::token` holds a plain `Option<String>` until converted into `BotToken`.
- `BotToken` implements neither `Display` nor `serde::Serialize`, formats `Debug` as
  `BotToken([redacted])`, and compares equal-length token bytes using `subtle::ConstantTimeEq`
  (tokens of different lengths return `false` immediately).
- `DiscordConfig` reads `DISCORD_BOT_TOKEN` and `DISCORD_TOKEN` via a raw string reader
  (`read_token`) so typed environment parse errors can never print the token. `Debug` on
  `DiscordConfig`, `Discord`, `Client`, `Endpoint`, `GatewayEndpoint`, `HttpRequest`,
  `HttpResponse`, `GatewayExchange`, and `RecordedGatewayIdentify` omits tokens, custom URL paths,
  query strings, header values, and request/response bodies.
- `WebSocketGatewayTransport` emits no `log` or `tracing` records containing frame payloads or close
  reasons and builds masked outbound Identify frames in `Zeroizing<Vec<u8>>`.
- `DiscordTransport` and `WebSocketGatewayTransport` map lower-level I/O and HTTP errors to fixed
  local diagnostics so raw peer text or URLs never surface in `Error::Communication`.
- `sanitize_peer_message` preserves only an explicit case-insensitive allowlist of recognized
  harmless Discord REST error descriptions (after rejecting oversized text, control characters, `%`,
  URLs, `authorization`, three-segment token shapes, and token overlap), returning
  `WITHHELD_DESCRIPTION` otherwise. `sanitize_transport_message` similarly preserves only fixed
  local diagnostic strings. `redact_token` fails closed to `REDACTED` when percent-bearing input
  decodes to credential text.
- `sanitize_gateway_error` enforces `MAX_GATEWAY_FRAME_BYTES` before JSON parsing and emits only
  the integer `"op"` opcode or a fixed withheld message.

### Snowflake, endpoint, and gateway handshake validation

- `Snowflake::parse` enforces `1..=20` ASCII decimal digits parsing to a non-zero `u64` on both
  construction and `serde::Deserialize`. Every channel ID (`POST /channels/{id}/messages`), user ID
  (`POST /users/@me/channels`), DM channel response `id`, and `discord:setup` OAuth client ID passes
  through `Snowflake::parse`.
- `Endpoint::parse`, `Endpoint::matches_request_url`, and `GatewayEndpoint::parse` reject non-HTTPS
  / non-WSS schemes outside numeric loopback IPs (`127.0.0.0/8` or `::1`; hostnames such as
  `localhost` are rejected on cleartext), userinfo, fragments, raw and percent-encoded `.`/`..`
  path segments before URL normalization, whitespace, and control characters.
- `DiscordTransport` verifies every outbound `HttpRequest::url` against
  `Endpoint::matches_request_url`, allowing only `channels/<snowflake>/messages`,
  `users/@me/channels`, and `gateway`.
- Redirects are disabled (`Policy::none()`), client retries are disabled (`retry::never()`), and
  `3xx` responses fail with `Error::Communication` so `Authorization: Bot <token>` is never
  forwarded to another host.
- Requests to `http://` numeric loopback endpoints use a separate `no_proxy()` client so ambient
  `HTTP_PROXY` variables cannot intercept cleartext local mock servers.
- `GET /gateway` omits the `Authorization` header. `Endpoint::is_default_discord_host` normalizes a
  single trailing DNS root dot on `discord.com`, `*.discord.com`, `discordapp.com`, and
  `*.discordapp.com`, and `GatewayEndpoint::parse_discovered` restricts discovered gateways for
  those endpoints to `wss://` on `discord.gg` or `*.discord.gg`.
- `WebSocketGatewayTransport` reads OP 10 (`Hello`) before sending OP 2 (`Identify`, with
  `intents: 0` and Gateway v10 properties) and `Client` requires OP 0 (`READY`), rejecting close
  codes such as `4004`, OP 9 (`Invalid Session`), unexpected opcodes, and timeouts.

### Response and frame bounds

- `DiscordTransport` stops streaming and returns `TransportError::ResponseTooLarge` as soon as
  `MAX_RESPONSE_BYTES` (1 MiB) is exceeded, which `Client` maps to `Error::ResponseTooLarge`. Both
  `decode_response` and `decode_http_error` check `MAX_RESPONSE_BYTES` before parsing JSON.
- `decode_response` rejects malformed, negative, fractional, or out-of-range 2xx `"code"` fields
  with `Error::InvalidResponse` so an unrepresentable error code cannot be treated as success.
- `WebSocketGatewayTransport` caps upgrade headers at 8 KiB, frames and reassembled messages at
  `MAX_GATEWAY_FRAME_BYTES` (64 KiB), and intermediate control/heartbeat frames at 8; verifies TLS
  certificates against `webpki-roots`; rejects masked server frames and RSV bits; and enforces
  connect, TLS, and total operation timeouts.
- `parse_retry_after` rejects NaN, infinity, negative numbers, and delays above 24 hours.

### Inbound HTTP interactions

- The Discord application public key comes from trusted application configuration. The request
  headers, timestamp, and body are untrusted. Keys with invalid point encodings or small order
  fail closed, as does a missing key.
- The middleware requires exactly one ASCII value for each signature header. The core accepts only
  fixed-width hexadecimal signatures and 1–20 ASCII decimal timestamp digits that fit in a `u64`.
- Ed25519 verification operates on public inputs: the public key, signature, timestamp and raw
  body. The receiver has no private signing key. Parsing branches on these inputs and reports
  fixed diagnostics without secret-dependent branching. The core independently checks the
  canonical scalar bound `S < L` even if Cargo enables Dalek's legacy compatibility feature.
  It calls `verify_strict` over the exact timestamp bytes followed by the raw body, which rejects
  small-order keys and signature points.
- The configurable freshness check rejects timestamps outside an inclusive window of five minutes
  in either direction by default. The middleware computes freshness after reading the body.
- The middleware rejects non-POST requests with HTTP 405 and `Allow: POST` before reading the
  body. It checks the body's lower size hint and each data frame against a configurable byte
  limit (256 KiB by default). Overflow returns HTTP 413 and a body read error returns HTTP 401.
  All middleware-generated responses carry `Cache-Control: no-store`.
- In `laravel-rust-http` 0.3.0, global `SpoofMethods` can buffer URL-encoded POST bodies with a
  known length up to the framework's default 2 MiB limit before route middleware runs. On a
  dedicated receiver, use `Application::configure().with_middleware(...)` to call
  `middleware.remove::<SpoofMethods>()` and let the route enforce its streaming byte cap first.
  If form method overrides are required elsewhere in the application, cap requests to the
  interaction path at the server or reverse proxy before any Laravel body reader runs.
- Only a verified request is parsed as JSON. It must be an object with unique keys, including in
  nested objects. Excessive nesting returns HTTP 400. The middleware answers PING only for top-level integer `type: 1` and forwards the
  original body bytes for other authenticated objects. Authentication errors return a generic
  HTTP 401 without including the signature, configured key, or body.

### Interaction fuzz coverage

- `interactions_verify` mutates the encoded public key, Ed25519 signature, timestamp, and raw body
  with a seed for a valid signed request.
- `interactions_json` signs every mutated body with a fixed test key before classifying it. Seeds
  cover PING, command data, escaped duplicate keys, malformed JSON, and excessive nesting.

### Testing fake guard

- `testing::fake()` refuses to install unless `APP_ENV=testing` (`Environment::Testing`).
- A poisoned fake state lock fails closed with `Error::Communication` rather than falling through to
  live network transports.

## Residual risks and application responsibilities

- **Interaction replays:** A captured valid request can be repeated within the configured freshness
  window. Keep production clocks synchronized and use application-level idempotency for commands
  with side effects. Attach verification before any middleware that parses or changes body bytes.
- **Markdown and mention injection:** Applications interpolating untrusted text into
  `DiscordMessage::body` should sanitize mentions or restrict mention permissions on the bot.
- **Secrets in payloads:** Message content, embeds, and components are delivered to Discord and
  stored in `DiscordFake`; applications should not place secrets inside notification text.
- **Custom transports:** Callers supplying a custom `Transport` or `GatewayTransport` receive the
  outbound `Authorization` header and OP 2 Identify JSON and must not log them.
