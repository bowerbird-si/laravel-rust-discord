# Discord threat model

This package sends notifications through the Discord Bot REST API (`https://discord.com/api/...`)
and performs a one-time gateway identify handshake (`wss://gateway.discord.gg`) via the
`discord:setup` console command (backed by `TungsteniteGatewayTransport` under the optional
`gateway` Cargo feature). Its primary secret is the Discord bot token, sent in the
`Authorization: Bot <token>` HTTP header and in the OP 2 Identify WebSocket frame. Its untrusted
inputs are HTTP and WebSocket replies from network peers, user-supplied message content and
snowflake identifiers, and environment configuration values.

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
| Bot token | Only the validated Discord REST API endpoint over TLS (or numeric loopback `http://` without proxies), the validated Discord WebSocket gateway during `discord:setup`, and a caller-supplied custom `Transport` or `GatewayTransport`. Never logs, errors, `Debug`, `Display`, `laravel::notification::fake()` summaries, or `DiscordFake` records. |
| Channel IDs, user IDs, and message payloads | Discord and the application's notification pipeline (encrypted when queued by Laravel for Rust). |

## Controls

### Bot token handling and redaction

- `BotToken` validates length (`1..=256` bytes) and allowed characters (ASCII letters, digits,
  `.`, `_`, `-`, `:`, `=`; rejects whitespace, control characters, slashes, quotes, and `..`) so
  header injection (`\r\n`) and malformed values are rejected before leaving the caller.
- `BotToken` stores its buffer in `zeroize::Zeroizing<String>`, uses constant-time equality,
  implements neither `Display` nor `serde::Serialize`, and formats `Debug` as `BotToken([redacted])`.
- `DiscordConfig` reads `DISCORD_BOT_TOKEN` and `DISCORD_TOKEN` via a raw string reader
  (`read_token`) so typed environment parse errors can never print the token. `Debug` on
  `DiscordConfig`, `Discord`, `Client`, `Endpoint`, `GatewayEndpoint`, `HttpRequest`, and
  `HttpResponse` omits tokens, custom URL paths, header values, and request/response bodies.
- `DiscordTransport` and `TungsteniteGatewayTransport` map `reqwest::Error` and
  `tungstenite::Error` to fixed local messages so raw peer text or URLs never surface in
  `Error::Communication`.
- `sanitize_peer_message` and `sanitize_transport_message` fail closed on strings over 256 bytes,
  control characters, `%`, URL schemes (`http://`, `https://`, `ws://`, `wss://`), `authorization`,
  three-segment Discord token shapes, or token fragments.
- `sanitize_gateway_error` never prints untrusted WebSocket text, emitting only the integer `"op"`
  opcode when parseable or a fixed withheld message otherwise.

### Snowflake and URL validation

- `Snowflake::parse` enforces `1..=20` ASCII decimal digits parsing to a non-zero `u64` on both
  construction and `serde::Deserialize`. Every channel ID (`POST /channels/{id}/messages`),
  user ID (`POST /users/@me/channels`), DM channel response `id`, and `discord:setup` OAuth client
  ID passes through `Snowflake::parse`.
- `Endpoint::parse` and `GatewayEndpoint::parse` reject non-HTTPS/WSS schemes outside numeric
  loopback IPs (`127.0.0.0/8` or `::1`; hostnames such as `localhost` are rejected on cleartext),
  userinfo, fragments, `..` segments, whitespace, and control characters.
- `DiscordTransport` verifies every outbound `HttpRequest::url` against
  `Endpoint::matches_request_url`, allowing only `channels/<snowflake>/messages`,
  `users/@me/channels`, and `gateway`.
- Redirects are disabled (`Policy::none()`), client retries are disabled (`retry::never()`), and
  `3xx` responses fail with `Error::Communication` so `Authorization: Bot <token>` is never
  forwarded to another host.
- Requests to `http://` numeric loopback endpoints use a separate `no_proxy()` client so ambient
  `HTTP_PROXY` variables cannot intercept cleartext local mock servers.
- `GET /gateway` omits the `Authorization` header. `GatewayEndpoint::parse_discovered` requires
  `wss://` on `discord.gg` or `*.discord.gg` whenever the REST endpoint targets `discord.com`,
  preventing a tampered `/gateway` response from exfiltrating the bot token to a third-party host.

### Response and frame bounds

- `DiscordTransport` streams HTTP chunks and stops reading once `MAX_RESPONSE_BYTES` (1 MiB) is
  exceeded; `decode_response` fails closed with `Error::ResponseTooLarge`.
- `TungsteniteGatewayTransport` configures `WebSocketConfig::max_message_size` and
  `max_frame_size` to `MAX_GATEWAY_FRAME_BYTES` (64 KiB), bounds control frames (max 8), verifies
  TLS certificates against `webpki-roots`, and wraps connect, TLS handshake, and frame exchange in
  explicit timeouts.
- `parse_retry_after` rejects NaN, infinity, negative numbers, and delays above 24 hours.

### Testing fake guard

- `testing::fake()` refuses to install unless `APP_ENV=testing` (`Environment::Testing`).

## Residual risks and application responsibilities

- **Markdown and mention injection:** Applications interpolating untrusted text into
  `DiscordMessage::body` should sanitize mentions or restrict mention permissions on the bot.
- **Secrets in payloads:** Message content, embeds, and components are delivered to Discord and
  stored in `DiscordFake`; applications should not place secrets inside notification text.
- **Custom transports:** Callers supplying a custom `Transport` or `GatewayTransport` receive the
  outbound `Authorization` header and OP 2 Identify JSON and must not log them.
