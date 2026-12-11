# Security

Trust boundaries, bot token protection, snowflake and endpoint validation, and application responsibilities for `laravel-rust-discord`.

## Reporting vulnerabilities

Report security issues privately through GitHub private vulnerability reporting as described in the [security policy](../SECURITY.md). Do not open public issues for suspected vulnerabilities.

## What the package enforces

### Bot token confidentiality

- `BotToken` validates tokens before they reach any HTTP header or WebSocket payload (1–256 bytes, ASCII letters, digits, `.`, `_`, `-`, `:`, `=`; rejects whitespace, control characters, slashes, quotes, and `..`).
- `BotToken` stores credentials in `zeroize::Zeroizing<String>`, implements neither `Display` nor `serde::Serialize`, compares bytes in constant time, and prints `BotToken([redacted])` in `Debug`.
- `DiscordConfig` reads `DISCORD_BOT_TOKEN` and `DISCORD_TOKEN` through a raw string env reader so typed-config parse errors cannot echo credentials. `Debug` on `DiscordConfig`, `Discord`, `Client`, `Endpoint`, `GatewayEndpoint`, `HttpRequest`, and `HttpResponse` never prints tokens, custom endpoint paths, header values, or request bodies.
- `sanitize_peer_message`, `sanitize_transport_message`, and `sanitize_gateway_error` fail closed on oversized strings, control characters (including ANSI terminal escapes and CR/LF), percent-encoding, URLs, `Authorization` text, Discord three-segment token shapes, or fragments of the active token.

### Snowflake validation

- Channel IDs, user IDs, and OAuth application client IDs are validated by `Snowflake::parse` (`1..=20` ASCII decimal digits parsing to a non-zero `u64`) before reaching `/channels/{id}/messages`, `{"recipient_id": ...}`, or `https://discord.com/oauth2/authorize?client_id=...`.
- `Snowflake` validates on `serde::Deserialize` as well as construction, preventing invalid IDs from entering through queued notification payloads.

### Endpoint, gateway, and transport isolation

- `Endpoint::parse` and `GatewayEndpoint::parse` require `https://` / `wss://` everywhere except numeric loopback IP literals (`127.0.0.0/8` and `::1`), and reject userinfo, fragments, `..` segments, whitespace, and control characters.
- `DiscordTransport` uses a dedicated `reqwest::Client` with redirects disabled (`Policy::none()`), retries disabled (`retry::never()`), and a separate `no_proxy()` client for `http://` numeric loopback endpoints so ambient proxy variables cannot intercept cleartext local test traffic.
- Every outbound request URL is verified against `Endpoint::matches_request_url`, restricting paths strictly to `channels/<snowflake>/messages`, `users/@me/channels`, and `gateway`.
- HTTP `3xx` redirect responses are rejected so `Authorization: Bot <token>` is never forwarded to another host.
- `GET /gateway` never sends the `Authorization` header. When `DISCORD_BASE_URI` targets `discord.com`, discovered gateway URLs are restricted to `wss://` on `discord.gg` or `*.discord.gg`.
- HTTP response bodies are streamed with a hard 1 MiB limit (`MAX_RESPONSE_BYTES`), and WebSocket gateway frames are capped at 64 KiB (`MAX_GATEWAY_FRAME_BYTES`) with timeouts on TCP connect, TLS handshake, and frame exchange.

### Testing fake guard

- `testing::fake()` refuses to install outside `APP_ENV=testing`, preventing production code from silencing delivery.

## What your application must still do

- **Keep secrets out of message bodies and embeds:** Message content, embeds, and components are sent to Discord and recorded in `DiscordFake` during tests. Never embed credentials or sensitive personal data in notification payloads.
- **Control mention and Markdown injection:** Untrusted user text interpolated into `DiscordMessage::body` can trigger `@everyone`, `@here`, or role mentions unless your bot permissions or Discord `allowed_mentions` settings restrict them.
- **Protect custom transports:** If you implement `Transport` or `GatewayTransport` directly on `laravel-rust-discord-core`, your implementation receives the `Authorization` header and OP 2 Identify frame and must not log them.

See the full internal [threat model](../design/threat-model.md) for assets and threat analysis.
