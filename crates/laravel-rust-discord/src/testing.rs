//! Testing fake for Discord notifications, DM channel resolution, and `discord:setup`
//! (`APP_ENV=testing` only).
//!
//! Each test application holds its own [`Discord`] service, so faking never leaks across tests.
//! Calling [`fake()`] outside `APP_ENV=testing` returns an error so production code can never
//! accidentally silence Discord delivery.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use laravel::config::app::Environment;
use laravel_rust_discord_core::{
    DiscordMessage, Error, GatewayEndpoint, GatewayIdentifyProperties, GatewayResolution, Snowflake,
};
use serde_json::{Value, json};

use crate::service::Discord;

/// A recorded Discord message captured by [`DiscordFake`].
#[derive(Debug, Clone, PartialEq)]
pub struct SentMessage {
    /// Target channel snowflake ID.
    pub channel_id: Snowflake,
    /// Structured [`DiscordMessage`] when sent via [`Discord::send`] or [`crate::DiscordChannel`].
    pub message: Option<DiscordMessage>,
    /// Exact JSON wire payload (`content`, optional `embeds`, optional `components`).
    pub payload: Value,
}

/// A recorded gateway identify attempt captured by [`DiscordFake`].
///
/// Never exposes the bot token, custom gateway paths, or query parameters; `gateway_url` holds
/// only [`GatewayEndpoint::safe_summary`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedGatewayIdentify {
    /// Safe origin summary of the gateway URL (`wss://host[:port]` or `ws://127.0.0.1[:port]`).
    pub gateway_url: String,
    /// Whether gateway discovery used the fallback URL.
    pub used_fallback: bool,
    /// Operating system string sent in OP 2 Identify properties.
    pub os: String,
    /// Browser string sent in OP 2 Identify properties.
    pub browser: String,
    /// Device string sent in OP 2 Identify properties.
    pub device: String,
}

/// Scripted failure returned by [`DiscordFake`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Failure {
    /// Simulates an HTTP error status from Discord (`Error::Http`).
    Http {
        /// HTTP status code (for example `404`, `429`, `500`).
        status: u16,
        /// Optional error message.
        message: Option<String>,
        /// Optional Discord API code.
        api_code: Option<i64>,
        /// Optional `Retry-After` delay.
        retry_after: Option<Duration>,
    },
    /// Simulates a 2xx API error (`code > 0`, `Error::Api`).
    Api {
        /// Positive Discord API error code (for example `10003`).
        code: i64,
        /// Error message.
        message: String,
    },
    /// Simulates a network or transport failure (`Error::Communication`).
    Communication(String),
    /// Simulates a WebSocket gateway identify failure (`Error::Gateway`).
    Gateway(String),
    /// Simulates a missing bot token (`Error::MissingToken`).
    MissingToken,
}

impl Failure {
    /// Creates an HTTP error failure.
    #[must_use]
    pub fn http(status: u16, message: impl Into<String>) -> Self {
        let msg = message.into();
        Self::Http {
            status,
            message: (!msg.is_empty()).then_some(msg),
            api_code: None,
            retry_after: None,
        }
    }

    /// Creates an HTTP 429 rate-limited failure with `retry_after`.
    #[must_use]
    pub fn rate_limited(retry_after: Duration) -> Self {
        Self::Http {
            status: 429,
            message: Some("You are being rate limited.".to_owned()),
            api_code: None,
            retry_after: Some(retry_after),
        }
    }

    /// Creates a 2xx Discord API error (`code > 0`).
    #[must_use]
    pub fn api(code: i64, message: impl Into<String>) -> Self {
        Self::Api {
            code,
            message: message.into(),
        }
    }

    /// Creates a transport communication failure.
    #[must_use]
    pub fn communication(message: impl Into<String>) -> Self {
        Self::Communication(message.into())
    }

    /// Creates a gateway identify failure.
    #[must_use]
    pub fn gateway(message: impl Into<String>) -> Self {
        Self::Gateway(message.into())
    }

    fn into_error(self) -> Error {
        match self {
            Self::Http {
                status,
                message,
                api_code,
                retry_after,
            } => Error::Http {
                status,
                message,
                api_code,
                retry_after,
            },
            Self::Api { code, message } => Error::Api { code, message },
            Self::Communication(msg) => Error::Communication(msg),
            Self::Gateway(msg) => Error::Gateway(msg),
            Self::MissingToken => Error::MissingToken,
        }
    }
}

#[derive(Debug, Default)]
struct Record {
    sent: Vec<SentMessage>,
    private_channel_requests: Vec<Snowflake>,
    private_channel_map: BTreeMap<Snowflake, Snowflake>,
    gateway_identifications: Vec<RecordedGatewayIdentify>,
    gateway_resolution: Option<GatewayResolution>,
    failures: VecDeque<Failure>,
    gateway_failures: VecDeque<Failure>,
    next_id: u64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct FakeState {
    record: Arc<Mutex<Record>>,
}

impl FakeState {
    pub(crate) fn record_send(
        &self,
        channel_id: &Snowflake,
        message: Option<&DiscordMessage>,
        payload: &Value,
    ) -> Result<Value, Error> {
        let mut guard = self
            .record
            .lock()
            .map_err(|_| Error::Communication("fake state lock poisoned".to_owned()))?;
        if let Some(failure) = guard.failures.pop_front() {
            return Err(failure.into_error());
        }
        guard.next_id = guard.next_id.saturating_add(1);
        let msg_id = 100_000_000_000_000_000u64.saturating_add(guard.next_id);
        guard.sent.push(SentMessage {
            channel_id: channel_id.clone(),
            message: message.cloned(),
            payload: payload.clone(),
        });
        Ok(json!({
            "id": msg_id.to_string(),
            "channel_id": channel_id.as_str(),
            "content": payload.get("content").and_then(Value::as_str).unwrap_or(""),
        }))
    }

    pub(crate) fn record_private_channel(&self, user_id: &Snowflake) -> Result<Snowflake, Error> {
        let mut guard = self
            .record
            .lock()
            .map_err(|_| Error::Communication("fake state lock poisoned".to_owned()))?;
        if let Some(failure) = guard.failures.pop_front() {
            return Err(failure.into_error());
        }
        guard.private_channel_requests.push(user_id.clone());
        if let Some(mapped) = guard.private_channel_map.get(user_id) {
            return Ok(mapped.clone());
        }
        guard.next_id = guard.next_id.saturating_add(1);
        let synthetic_id = 200_000_000_000_000_000u64.saturating_add(guard.next_id);
        Snowflake::from_u64(synthetic_id)
    }

    pub(crate) fn gateway_resolution(&self) -> Result<GatewayResolution, Error> {
        let guard = self
            .record
            .lock()
            .map_err(|_| Error::Communication("fake state lock poisoned".to_owned()))?;
        Ok(guard
            .gateway_resolution
            .clone()
            .unwrap_or_else(|| GatewayResolution {
                endpoint: GatewayEndpoint::default(),
                used_fallback: false,
            }))
    }

    pub(crate) fn record_gateway_identify(
        &self,
        resolution: &GatewayResolution,
        properties: &GatewayIdentifyProperties,
    ) -> Result<(), Error> {
        let mut guard = self
            .record
            .lock()
            .map_err(|_| Error::Communication("fake state lock poisoned".to_owned()))?;
        guard.gateway_identifications.push(RecordedGatewayIdentify {
            gateway_url: resolution.endpoint.safe_summary().to_owned(),
            used_fallback: resolution.used_fallback,
            os: properties.os.clone(),
            browser: properties.browser.clone(),
            device: properties.device.clone(),
        });
        if let Some(failure) = guard.gateway_failures.pop_front() {
            return Err(failure.into_error());
        }
        Ok(())
    }

    fn push_failure(&self, failure: Failure) {
        if let Ok(mut guard) = self.record.lock() {
            guard.failures.push_back(failure);
        }
    }

    fn push_gateway_failure(&self, failure: Failure) {
        if let Ok(mut guard) = self.record.lock() {
            guard.gateway_failures.push_back(failure);
        }
    }

    fn map_private_channel(&self, user_id: Snowflake, channel_id: Snowflake) {
        if let Ok(mut guard) = self.record.lock() {
            guard.private_channel_map.insert(user_id, channel_id);
        }
    }

    fn set_gateway_resolution(&self, resolution: GatewayResolution) {
        if let Ok(mut guard) = self.record.lock() {
            guard.gateway_resolution = Some(resolution);
        }
    }

    fn sent(&self) -> Vec<SentMessage> {
        self.record.lock().map(|g| g.sent.clone()).unwrap_or_default()
    }

    fn private_channel_requests(&self) -> Vec<Snowflake> {
        self.record
            .lock()
            .map(|g| g.private_channel_requests.clone())
            .unwrap_or_default()
    }

    fn gateway_identifications(&self) -> Vec<RecordedGatewayIdentify> {
        self.record
            .lock()
            .map(|g| g.gateway_identifications.clone())
            .unwrap_or_default()
    }

    fn clear(&self) {
        if let Ok(mut guard) = self.record.lock() {
            guard.sent.clear();
            guard.private_channel_requests.clear();
            guard.gateway_identifications.clear();
            guard.failures.clear();
            guard.gateway_failures.clear();
            guard.next_id = 0;
        }
    }
}

/// Handle to the installed Discord testing fake.
#[derive(Debug, Clone)]
pub struct DiscordFake {
    discord: Discord,
}

impl DiscordFake {
    /// Queues a scripted [`Failure`] for the next REST send or private-channel call.
    pub fn fail_next(&self, failure: Failure) -> &Self {
        if let Ok(Some(state)) = self.discord.fake() {
            state.push_failure(failure);
        }
        self
    }

    /// Queues a scripted [`Failure`] for the next `discord:setup` gateway identify call.
    pub fn fail_gateway_next(&self, failure: Failure) -> &Self {
        if let Ok(Some(state)) = self.discord.fake() {
            state.push_gateway_failure(failure);
        }
        self
    }

    /// Maps `user_id` to a specific synthetic DM `channel_id` returned by
    /// [`Discord::get_private_channel`].
    pub fn map_private_channel(&self, user_id: Snowflake, channel_id: Snowflake) -> &Self {
        if let Ok(Some(state)) = self.discord.fake() {
            state.map_private_channel(user_id, channel_id);
        }
        self
    }

    /// Configures the gateway endpoint and fallback flag returned by gateway discovery.
    pub fn respond_gateway(&self, endpoint: GatewayEndpoint, used_fallback: bool) -> &Self {
        if let Ok(Some(state)) = self.discord.fake() {
            state.set_gateway_resolution(GatewayResolution {
                endpoint,
                used_fallback,
            });
        }
        self
    }

    /// Clears all recorded messages, DM requests, gateway calls, and queued failures.
    pub fn reset(&self) -> &Self {
        if let Ok(Some(state)) = self.discord.fake() {
            state.clear();
        }
        self
    }

    /// Returns all recorded messages in send order.
    #[must_use]
    pub fn sent(&self) -> Vec<SentMessage> {
        self.discord
            .fake()
            .ok()
            .flatten()
            .map(|s| s.sent())
            .unwrap_or_default()
    }

    /// Returns recorded messages targeting `channel_id`.
    #[must_use]
    pub fn sent_to(&self, channel_id: &Snowflake) -> Vec<SentMessage> {
        self.sent()
            .into_iter()
            .filter(|msg| &msg.channel_id == channel_id)
            .collect()
    }

    /// Returns all user IDs passed to [`Discord::get_private_channel`].
    #[must_use]
    pub fn private_channel_requests(&self) -> Vec<Snowflake> {
        self.discord
            .fake()
            .ok()
            .flatten()
            .map(|s| s.private_channel_requests())
            .unwrap_or_default()
    }

    /// Returns all gateway identify attempts captured by the fake.
    #[must_use]
    pub fn gateway_identifications(&self) -> Vec<RecordedGatewayIdentify> {
        self.discord
            .fake()
            .ok()
            .flatten()
            .map(|s| s.gateway_identifications())
            .unwrap_or_default()
    }

    /// Panics unless exactly `count` messages were recorded.
    #[track_caller]
    pub fn assert_sent_times(&self, count: usize) -> &Self {
        let sent = self.sent();
        assert_eq!(
            sent.len(),
            count,
            "expected {count} Discord message(s), got {}: {sent:?}",
            sent.len()
        );
        self
    }

    /// Panics unless zero messages were recorded.
    #[track_caller]
    pub fn assert_nothing_sent(&self) -> &Self {
        self.assert_sent_times(0)
    }

    /// Panics unless at least one recorded message to `channel_id` satisfies `predicate`.
    #[track_caller]
    pub fn assert_sent_to(&self, channel_id: &Snowflake, predicate: impl Fn(&SentMessage) -> bool) -> &Self {
        let sent = self.sent_to(channel_id);
        assert!(
            sent.iter().any(predicate),
            "expected a Discord message to {channel_id} matching predicate, got: {sent:?}"
        );
        self
    }
}

/// Installs a fake on the current application's [`Discord`] service.
///
/// Intercepts sends through [`crate::DiscordChannel`], [`Discord::send`], [`Discord::send_raw`],
/// [`Discord::get_private_channel`], and `discord:setup` gateway calls (even without a configured
/// bot token). Direct calls on [`Discord::client`] still use the live HTTP transport. Refuses
/// outside `APP_ENV=testing` so production code cannot silence notifications.
///
/// # Errors
///
/// Returns an error if the service cannot be resolved, `APP_ENV` is not `testing`, or the fake
/// state lock is poisoned.
pub async fn fake() -> laravel::Result<DiscordFake> {
    let discord = (*laravel::resolve::<Discord>().await?).clone();
    if !matches!(laravel::config().app.env, Environment::Testing) {
        return Err(laravel::abort_with(
            500,
            "the Discord fake can only be installed in the testing environment (APP_ENV=testing)",
        ));
    }
    discord.set_fake(Some(FakeState::default()))?;
    Ok(DiscordFake { discord })
}

/// Removes any installed fake so calls go to the real HTTP and WebSocket transports again.
///
/// # Errors
///
/// Returns an error if the service cannot be resolved or the fake state lock is poisoned.
pub async fn restore() -> laravel::Result<()> {
    let discord = (*laravel::resolve::<Discord>().await?).clone();
    discord.set_fake(None)?;
    Ok(())
}
