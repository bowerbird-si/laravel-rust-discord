# Changelog

All notable changes to this package. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow the package standards'
versioning rules: while the version is `0.x`, a minor release may break, a patch never does.

## [Unreleased]

## [0.5.0] - 2026-12-27

Requires `laravel-rust` 0.7 (was 0.5).

### Changed

- **Breaking:** requires `laravel-rust` 0.7 (was 0.5).

### Migration from 0.4
Update both dependencies if you use the Laravel adapter.
Before:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-discord = "0.4"
```

After:

```toml
[dependencies]
laravel-rust = "0.7"
laravel-rust-discord = "0.5"
```

If you use only `laravel-rust-discord-core`, update it to `"0.5"`. The core crate remains independent of Laravel.

## [0.4.0] - 2026-12-23

Requires `laravel-rust` 0.5 (was 0.4).

### Changed

- **Breaking:** requires `laravel-rust` 0.5 (was 0.4).

### Added

- A Discord community badge, a "Questions and help" contact in the issue chooser and `SUPPORT.md`.

### Fixed

- The install commands and requirement lines in the README and the guides name the current versions.

### Migration from 0.3

Update both dependencies if you use the Laravel adapter.

Before:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-discord = "0.3"
```

After:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-discord = "0.4"
```

If you use only `laravel-rust-discord-core`, update it to `"0.4"`. The core crate remains independent of Laravel.

## [0.3.0] - 2026-12-17

Requires `laravel-rust` 0.4 (was 0.3).

### Changed

- **Breaking:** requires `laravel-rust` 0.4 (was 0.3).

### Migration from 0.2

Update both dependencies if you use the Laravel adapter.

Before:

```toml
[dependencies]
laravel-rust = "0.3"
laravel-rust-discord = "0.2"
```

After:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-discord = "0.3"
```

If you use only `laravel-rust-discord-core`, update it to `"0.3"`. The core crate remains independent of Laravel.

## [0.2.0] - 2026-12-14

### Added

- The opt-in `interactions` feature verifies Discord HTTP interaction signatures in the core crate
  and adds Laravel route middleware in the adapter. The middleware responds to authenticated PING
  requests and forwards other authenticated JSON objects with their original body bytes.
- Configurable body limit and timestamp freshness window with defaults of 256 KiB and five minutes.

### Upgrade from 0.1

Update your Cargo dependencies to `0.2`. Existing notification and gateway setup code uses the same
APIs and configuration. To receive HTTP interactions, enable the new feature, configure the
application's Ed25519 public key, and mount the middleware on your Discord POST endpoint. See the
[HTTP interactions guide](docs/interactions.md).

## [0.1.1] - 2026-12-12

### Added

- Fuzz the RFC 6455 upgrade response parser and frame decoder with an in-memory peer and a seed corpus. The gateway wire behavior and public API are unchanged.

## [0.1.0] - 2026-12-12

Requires `laravel-rust` 0.3. Follows `laravel-notification-channels/discord` 1.8.0 (`full` parity: 15 covered, 2 diverged, 0 planned against 38 PHP 8.5 conformance fixtures).

### Added

- `laravel-rust-discord-core`: framework-free `DiscordMessage` builder (`body`, `embed`, `add_embed`, `embeds`, `components`, `to_payload`), validated `Snowflake` identifiers, zeroizing constant-time `BotToken` wrapper, fail-closed redaction and peer error sanitization, validated `Endpoint` / `GatewayEndpoint`, exact decimal 2xx error-code decoding, and `Client` over `Transport` / `GatewayTransport` (`send`, `send_raw`, `get_private_channel`, `get_gateway`, `get_gateway_or_default`, `identify_gateway`).
- `laravel-rust-discord`: Laravel for Rust 0.3 adapter with `DiscordConfig`, `DiscordServiceProvider`, `Discord` container service, `DiscordChannel` (`DiscordRoute::Channel` and `DiscordRoute::DirectMessage`), `DiscordTarget`, dedicated no-redirect `DiscordTransport`, `SetupCommand` (`discord:setup`), optional `gateway` feature providing the zero-logging RFC 6455 `WebSocketGatewayTransport` (Discord Gateway v10 `Hello -> Identify -> READY` with OP 1 heartbeat servicing), and `testing::fake()` guarded to `APP_ENV=testing`.
- Conformance oracle in `conformance/` (38 PHP 8.5 fixtures), internal threat model (`design/threat-model.md`), two fuzz targets with seed corpora (`fuzz/`), compiled `quickstart` example, and user documentation (`docs/`).
