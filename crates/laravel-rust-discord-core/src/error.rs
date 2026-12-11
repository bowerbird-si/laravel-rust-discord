//! Typed errors for Discord builders, validation, REST API requests, and gateway identify.
//!
//! PHP: `NotificationChannels\Discord\Exceptions\CouldNotSendNotification`.

use std::fmt;
use std::time::Duration;

/// An error produced while validating inputs, calling the Discord REST API, or identifying
/// over the Discord WebSocket gateway.
///
/// Bot tokens are redacted from every error variant and formatted output.
/// PHP: `NotificationChannels\Discord\Exceptions\CouldNotSendNotification`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// No bot token was configured on the client.
    #[error("You must provide your Discord bot token to make any API requests.")]
    MissingToken,

    /// The supplied bot token is malformed or contains disallowed characters.
    #[error("Invalid Discord bot token: {0}.")]
    InvalidToken(&'static str),

    /// A Discord channel, user, or OAuth application client ID is not a valid snowflake.
    #[error("Invalid Discord snowflake ID: {0}.")]
    InvalidSnowflake(&'static str),

    /// The configured REST API base URI is invalid or uses an unsafe scheme or component.
    #[error("Invalid Discord API base URI: {0}.")]
    InvalidEndpoint(&'static str),

    /// The configured or discovered WebSocket gateway URI is invalid or disallowed.
    #[error("Invalid Discord gateway URI: {0}.")]
    InvalidGatewayEndpoint(&'static str),

    /// Discord responded with an HTTP error status (4xx or 5xx).
    ///
    /// PHP: `CouldNotSendNotification::serviceRespondedWithAnHttpError()`.
    #[error("{}", format_http_error(*status, message.as_deref()))]
    Http {
        /// The HTTP status code returned by Discord.
        status: u16,
        /// The sanitized error message from Discord's JSON response, when present and non-empty.
        message: Option<String>,
        /// Optional Discord JSON error code when present in the HTTP error payload.
        api_code: Option<i64>,
        /// Optional rate-limit retry delay parsed from `Retry-After` or JSON `retry_after`.
        retry_after: Option<Duration>,
    },

    /// Discord returned a 2xx JSON response containing a positive API error `code`.
    ///
    /// PHP: `CouldNotSendNotification::serviceRespondedWithAnApiError()`.
    #[error("Discord responded with an API error: {code}: {message}")]
    Api {
        /// The positive Discord API error code (`code > 0`).
        code: i64,
        /// The sanitized error message from Discord's response.
        message: String,
    },

    /// Transport or network communication with Discord failed.
    ///
    /// PHP: `CouldNotSendNotification::serviceCommunicationError()`.
    #[error("Communication with Discord failed: {0}")]
    Communication(String),

    /// The HTTP response body exceeded [`crate::MAX_RESPONSE_BYTES`].
    #[error("Discord response exceeded the {limit}-byte limit.")]
    ResponseTooLarge {
        /// The configured byte limit.
        limit: usize,
    },

    /// Discord returned a response body that could not be decoded as expected JSON.
    #[error("Discord returned an invalid response: {0}")]
    InvalidResponse(String),

    /// The Discord WebSocket gateway handshake failed or rejected identification.
    #[error("Discord gateway identify failed: {0}")]
    Gateway(String),

    /// Payload serialization failed.
    #[error("Failed to serialize Discord payload: {0}")]
    Serialization(String),
}

impl Error {
    /// Returns the HTTP status code when this error came from [`Error::Http`].
    #[must_use]
    pub const fn status_code(&self) -> Option<u16> {
        match self {
            Self::Http { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// Returns the Discord JSON error code from [`Error::Api`] or [`Error::Http`], when available.
    #[must_use]
    pub const fn api_code(&self) -> Option<i64> {
        match self {
            Self::Api { code, .. } => Some(*code),
            Self::Http { api_code, .. } => *api_code,
            _ => None,
        }
    }

    /// Returns the parsed `Retry-After` delay when Discord rate-limited the request.
    #[must_use]
    pub const fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::Http { retry_after, .. } => *retry_after,
            _ => None,
        }
    }
}

fn format_http_error(status: u16, message: Option<&str>) -> HttpErrorDisplay<'_> {
    HttpErrorDisplay { status, message }
}

struct HttpErrorDisplay<'a> {
    status: u16,
    message: Option<&'a str>,
}

impl fmt::Display for HttpErrorDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.message {
            Some(msg) => write!(f, "Discord responded with an HTTP error: {}: {msg}", self.status),
            None => write!(f, "Discord responded with an HTTP error: {}", self.status),
        }
    }
}
