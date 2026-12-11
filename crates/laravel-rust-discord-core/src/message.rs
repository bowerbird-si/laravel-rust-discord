//! Fluent Discord message builder matching `NotificationChannels\Discord\DiscordMessage`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A Discord Bot API message payload with text content, optional embeds, and optional components.
///
/// PHP: `NotificationChannels\Discord\DiscordMessage`.
///
/// Serializing via [`DiscordMessage::to_payload`] produces the exact JSON shape expected by
/// `POST /channels/{channel}/messages` and assembled by PHP's `DiscordChannel::send()`:
///
/// - `"content"` is always present (even when empty `""`);
/// - `"embeds"` is present only when at least one non-empty embed is attached;
/// - `"components"` is present only when at least one component is attached.
///
/// ```
/// use laravel_rust_discord_core::DiscordMessage;
/// use serde_json::json;
///
/// let msg = DiscordMessage::create("Hello, Discord!")
///     .embed(json!({"title": "Object Title", "url": "https://discord.com"}))
///     .components(vec![json!({
///         "type": 1,
///         "components": [{"type": 2, "label": "Test", "style": 1, "custom_id": "primary"}]
///     })]);
///
/// let payload = msg.to_payload();
/// assert_eq!(payload["content"], "Hello, Discord!");
/// assert_eq!(payload["embeds"][0]["title"], "Object Title");
/// assert_eq!(payload["components"][0]["type"], 1);
/// ```
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DiscordMessage {
    /// Text content of the message (`content` on the wire).
    ///
    /// PHP: `DiscordMessage::$body`.
    #[serde(default)]
    pub body: String,

    /// Attached embed objects (`embeds` on the wire when non-empty).
    ///
    /// PHP: `DiscordMessage::$embed` (single embed wrapped as `[$message->embed]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    embeds: Vec<Value>,

    /// Attached message component objects (`components` on the wire when non-empty).
    ///
    /// PHP: `DiscordMessage::$components`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    components: Vec<Value>,
}

impl DiscordMessage {
    /// Creates an empty [`DiscordMessage`] with empty body, no embeds, and no components.
    ///
    /// PHP: `new DiscordMessage()`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a [`DiscordMessage`] initialized with `body`.
    ///
    /// PHP: `DiscordMessage::create($body)`.
    #[must_use]
    pub fn create(body: impl Into<String>) -> Self {
        Self {
            body: body.into(),
            embeds: Vec::new(),
            components: Vec::new(),
        }
    }

    /// Sets the text content of the message, replacing any previous value.
    ///
    /// PHP: `DiscordMessage::body($body)`.
    #[must_use]
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = body.into();
        self
    }

    /// Sets a single embed object, replacing any previously attached embeds.
    ///
    /// Empty objects (`{}`), empty arrays (`[]`), and `null` clear the embeds so `"embeds"` is
    /// omitted from the wire payload, matching PHP's `count($message->embed) > 0` check.
    ///
    /// PHP: `DiscordMessage::embed($embed)`.
    #[must_use]
    pub fn embed(mut self, embed: Value) -> Self {
        self.embeds.clear();
        if !is_empty_embed(&embed) {
            self.embeds.push(embed);
        }
        self
    }

    /// Appends an additional embed object to the message.
    ///
    /// Empty objects (`{}`), empty arrays (`[]`), and `null` are ignored.
    #[must_use]
    pub fn add_embed(mut self, embed: Value) -> Self {
        if !is_empty_embed(&embed) {
            self.embeds.push(embed);
        }
        self
    }

    /// Replaces the message's embeds with the provided list, ignoring empty entries.
    #[must_use]
    pub fn embeds(mut self, embeds: impl IntoIterator<Item = Value>) -> Self {
        self.embeds = embeds
            .into_iter()
            .filter(|embed| !is_empty_embed(embed))
            .collect();
        self
    }

    /// Sets the message components array, replacing any previous components.
    ///
    /// An empty slice omits `"components"` from the wire payload, matching PHP's
    /// `count($message->components) > 0` check.
    ///
    /// PHP: `DiscordMessage::components($components)`.
    #[must_use]
    pub fn components(mut self, components: impl IntoIterator<Item = Value>) -> Self {
        self.components = components.into_iter().collect();
        self
    }

    /// Returns the text content of the message.
    #[must_use]
    pub fn body_text(&self) -> &str {
        &self.body
    }

    /// Returns the attached embed objects.
    #[must_use]
    pub fn embed_list(&self) -> &[Value] {
        &self.embeds
    }

    /// Returns the attached component objects.
    #[must_use]
    pub fn component_list(&self) -> &[Value] {
        &self.components
    }

    /// Builds the Discord REST API JSON payload (`content`, optional `embeds`, optional `components`).
    ///
    /// PHP: payload construction in `DiscordChannel::send()`.
    #[must_use]
    pub fn to_payload(&self) -> Value {
        let mut map = Map::new();
        map.insert("content".to_owned(), Value::String(self.body.clone()));
        if !self.embeds.is_empty() {
            map.insert("embeds".to_owned(), Value::Array(self.embeds.clone()));
        }
        if !self.components.is_empty() {
            map.insert("components".to_owned(), Value::Array(self.components.clone()));
        }
        Value::Object(map)
    }
}

impl From<String> for DiscordMessage {
    fn from(body: String) -> Self {
        Self::create(body)
    }
}

impl From<&str> for DiscordMessage {
    fn from(body: &str) -> Self {
        Self::create(body)
    }
}

fn is_empty_embed(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        Value::Array(arr) => arr.is_empty(),
        _ => false,
    }
}
