# Messages

Build Discord message payloads with body text, embeds, and interactive components using `DiscordMessage` in `laravel-rust-discord` or `laravel-rust-discord-core`.

## Body text

`DiscordMessage::create` and `.body(...)` set the `"content"` field sent to Discord. Discord supports basic Markdown (`**bold**`, `*italic*`, inline code, and code blocks). `"content"` is always emitted on the wire, even when empty (`""`), matching `laravel-notification-channels/discord` 1.8.0:

```rust
use laravel_rust_discord::DiscordMessage;

let empty = DiscordMessage::new();
assert_eq!(empty.to_payload()["content"], "");

let plain = DiscordMessage::create("Build #42 finished.");
assert_eq!(plain.to_payload()["content"], "Build #42 finished.");

let replaced = DiscordMessage::create("Draft").body("Final body");
assert_eq!(replaced.to_payload()["content"], "Final body");
```

`DiscordMessage` also implements `From<&str>` and `From<String>`, so `ToChannel::message` can return a plain string or a `DiscordMessage`.

## Embeds

Call `.embed(...)` to attach a single Discord embed object, matching PHP's `DiscordMessage::embed($embed)`. Calling `.embed(...)` again replaces the previous embed. Passing an empty JSON object (`{}`), an empty JSON array (`[]`), or `null` clears embeds so `"embeds"` is omitted from the wire payload:

```rust
use laravel_rust_discord::DiscordMessage;
use serde_json::json;

let msg = DiscordMessage::create("Alert").embed(json!({
    "title": "Deployment Complete",
    "description": "Release `v1.0.0` is live.",
    "url": "https://example.com/releases/v1.0.0",
    "color": 5_814_783,
    "fields": [
        {"name": "Environment", "value": "staging", "inline": true},
        {"name": "Commit", "value": "abc1234", "inline": true},
    ],
}));

let payload = msg.to_payload();
assert_eq!(payload["embeds"][0]["title"], "Deployment Complete");
```

To attach more than one embed in Rust, use `.add_embed(...)` or `.embeds(...)`:

```rust
use laravel_rust_discord::DiscordMessage;
use serde_json::json;

let msg = DiscordMessage::create("Summary")
    .add_embed(json!({"title": "Part 1"}))
    .add_embed(json!({"title": "Part 2"}));

assert_eq!(msg.embed_list().len(), 2);
```

## Components

Call `.components(...)` with an iterator of Discord message component objects (such as action rows containing buttons or select menus). Passing an empty collection omits `"components"` from the wire payload:

```rust
use laravel_rust_discord::DiscordMessage;
use serde_json::json;

let msg = DiscordMessage::create("Choose an action").components(vec![json!({
    "type": 1,
    "components": [{
        "type": 2,
        "label": "Approve",
        "style": 1,
        "custom_id": "approve_deploy",
    }],
})]);

assert_eq!(msg.to_payload()["components"][0]["type"], 1);
```

## Queued serialization

`DiscordMessage` derives `serde::Serialize` and `serde::Deserialize`, so notifications using `DiscordChannel` work with queued delivery in Laravel for Rust without custom serialization glue.

## Wire payload shape

`DiscordMessage::to_payload()` produces a JSON object for `POST /channels/{channel_id}/messages`:

```json
{
  "content": "Hello, Discord!",
  "embeds": [
    {
      "title": "Object Title",
      "url": "https://discord.com"
    }
  ],
  "components": [
    {
      "type": 1,
      "components": [
        {
          "type": 2,
          "label": "Test",
          "style": 1,
          "custom_id": "primary"
        }
      ]
    }
  ]
}
```

When no embeds or components are attached, those keys are omitted rather than sent as empty arrays.
