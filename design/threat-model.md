# Discord threat model

This package sends notifications through the Discord Bot REST API (`https://discord.com/api/...`)
and optionally performs a one-time gateway identify handshake (`wss://gateway.discord.gg`) via the
`discord:setup` console command. Its primary secret is the Discord bot token, sent in the
`Authorization: Bot <token>` HTTP header and in the OP 2 Identify WebSocket frame. Its untrusted
inputs are HTTP and WebSocket replies from network peers, user-supplied message content and
snowflake identifiers, and environment configuration values.

## Trust boundaries

- **The bot token** comes from `DISCORD_BOT_TOKEN` (or `DiscordConfig::bot_token`). Anyone holding
  the token can send messages and open DM channels as the bot.
- **The REST API endpoint** (`https://discord.com/api` by default) is a network peer reached over
  HTTPS, or plain HTTP strictly on numeric loopback (`127.0.0.0/8` or `::1`) for local mock
  servers. Its responses (status codes, headers, JSON and non-JSON bodies) are untrusted bytes.
- **The WebSocket gateway endpoint** (`wss://gateway.discord.gg` by default) is a network peer
  reached over WSS, or plain WS strictly on numeric loopback (`127.0.0.0/8` or `::1`) for local
  mock servers. Discovered URLs from `GET /gateway` are untrusted peer output.
- **Application inputs** supply channel IDs, user IDs, OAuth client IDs, message body text, embeds,
  and components.
- **The environment** supplies `DISCORD_BOT_TOKEN`, `DISCORD_BASE_URI`, `DISCORD_GATEWAY_URL`,
  `DISCORD_TIMEOUT`, `DISCORD_CONNECT_TIMEOUT`, and ambient `HTTP_PROXY`/`HTTPS_PROXY` variables.

## Assets

| Asset | Who may see it |
| --- | --- |
| Bot token | Only the validated Discord REST API endpoint over TLS (or numeric loopback `http://` without proxies), the validated Discord WebSocket gateway during `discord:setup`, and a caller-supplied custom transport. Never logs, errors, `Debug`, `Display`, `laravel::notification::fake()` summaries, or `DiscordFake` records. |
| Channel IDs, user IDs, and message payloads | Discord and the application's notification pipeline. |

## Controls

- **Bot token handling:** `BotToken` validates characters and length (no whitespace, control
  characters, or path separators), stores the value in `zeroize::Zeroizing<String>`, implements
  neither `Display` nor `Serialize`, and prints `BotToken([redacted])` in `Debug`.
- **Snowflake validation:** Channel IDs, user IDs, and OAuth client IDs are validated as Discord
  snowflakes (`1..=20` ASCII digits, non-zero `u64`) before reaching any URL path, request body, or
  OAuth invite link, blocking path traversal and query injection.
- **Endpoint and redirect safety:** `Endpoint::parse` and `GatewayEndpoint::parse` permit `https://`
  / `wss://` everywhere and `http://` / `ws://` only on numeric loopback IPs. Redirects are
  disabled and 3xx responses rejected so `Authorization: Bot <token>` is never forwarded. Loopback
  `http://` requests use a separate `no_proxy()` client.
- **Bounded, fail-closed peer decoding:** HTTP response reads stop above `MAX_RESPONSE_BYTES` (1 MiB)
  and WebSocket frames stop above `MAX_GATEWAY_FRAME_BYTES` (64 KiB). Peer error strings are
  sanitized fail-closed so reflected tokens, URLs, or control characters cannot leak.
- **Testing fake guard:** `testing::fake()` refuses to install outside `APP_ENV=testing`.
