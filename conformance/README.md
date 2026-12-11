# Conformance

PHP is the oracle. The pinned PHP project in `php/` runs every case through
`laravel-notification-channels/discord` 1.8.0 and writes deterministic JSON fixtures to `fixtures/`.
The Rust tests compare the package's output against these fixtures and name the case `id` on any mismatch.

```text
conformance/
├── php/           Composer project pinning laravel-notification-channels/discord 1.8.0
│   └── generate.php  generates all fixtures with a Guzzle MockHandler and synthetic token
├── fixtures/      PHP's generated output, committed with manifest.json provenance
└── generate.sh    regeneration command named in parity.toml
```

## Nothing reaches Discord

- Every case uses a synthetic bot token (`SYNTHETIC-DISCORD-BOT-TOKEN`) and synthetic Discord snowflake
  IDs (`123456789012345678`, `0123456789`, `987654321098765432`, `111222333444555666`).
- Every HTTP request is intercepted by Guzzle's `MockHandler`; no network socket is opened.
- Every WebSocket exchange in `SetupCommand` is intercepted by an in-memory subclass overriding
  `getSocket()`, `confirm()`, `ask()`, `warn()`, `info()`, and `error()`.

## Counting rule

A case is one object with an `"id"` inside `cases[]` in any fixture file except `manifest.json`.
`parity.toml` records the total under `[fixtures] count` and `manifest.json` repeats it as `cases`.
The Go port (`laravel-go-discord`) syncs these fixtures via `scripts/kit parity sync`.

## Regenerate

```sh
scripts/kit parity regenerate
scripts/kit parity check
```

Never edit fixture files by hand.
