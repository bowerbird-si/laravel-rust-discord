//! Route middleware for authenticated Discord HTTP interactions.

use std::time::Duration;

use http_body_util::BodyExt;
use laravel::axum::body::{Body, HttpBody};
use laravel::http::{HeaderMap, HeaderValue, Middleware, Next, Request, Response, StatusCode, header};

pub use laravel_rust_discord_core::interactions::{
    DEFAULT_MAX_CLOCK_SKEW, DEFAULT_MAX_INTERACTION_BODY_BYTES, InteractionVerifier, InteractionVerifyError,
    VerifiedInteraction,
};

const SIGNATURE: &str = "x-signature-ed25519";
const TIMESTAMP: &str = "x-signature-timestamp";

/// Verifies Discord HTTP interactions and responds to authenticated PINGs.
///
/// Attach this middleware to the interaction endpoint before any middleware that parses or changes
/// the body. Mount it on a route without session-based CSRF checks. An unconfigured middleware
/// rejects every request with HTTP 401.
///
/// ```
/// use laravel::Application;
/// use laravel_rust_discord::{DiscordConfig, interactions::InteractionMiddleware};
///
/// let _builder = Application::configure()
///     .with_config(|config, env| {
///         config.set(DiscordConfig::from_env(env));
///     })
///     .with_routing(|routing, config| {
///         let middleware = InteractionMiddleware::new(
///             config.section::<DiscordConfig>().interactions_public_key.as_deref(),
///         );
///         routing.api(move |router| {
///             router.post("/discord/interactions", || async { "handled" }).middleware(middleware);
///         });
///     });
/// ```
#[derive(Clone)]
pub struct InteractionMiddleware {
    verifier: Option<InteractionVerifier>,
    max_body_bytes: usize,
}

impl InteractionMiddleware {
    /// Configures the route with the Discord application's hexadecimal Ed25519 public key.
    ///
    /// Missing and invalid keys put the endpoint in a fail-closed state. Use
    /// [`InteractionVerifier::new`] if you need to report invalid configuration at startup.
    #[must_use]
    pub fn new(public_key: Option<&str>) -> Self {
        Self {
            verifier: public_key.and_then(|key| InteractionVerifier::new(key).ok()),
            max_body_bytes: DEFAULT_MAX_INTERACTION_BODY_BYTES,
        }
    }

    /// Sets the maximum request body size in bytes.
    #[must_use]
    pub fn with_max_body_bytes(mut self, max_body_bytes: usize) -> Self {
        self.max_body_bytes = max_body_bytes;
        self.verifier = self
            .verifier
            .map(|verifier| verifier.with_max_body_bytes(max_body_bytes));
        self
    }

    /// Sets the allowed past or future timestamp skew in whole seconds (default: 300 seconds).
    ///
    /// Set `None` for offline use to skip freshness checks while still verifying signatures.
    #[must_use]
    pub fn with_max_clock_skew(mut self, max_clock_skew: Option<Duration>) -> Self {
        self.verifier = self
            .verifier
            .map(|verifier| verifier.with_max_clock_skew(max_clock_skew));
        self
    }
}

impl Middleware for InteractionMiddleware {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let unauthorized = || Response::new(StatusCode::UNAUTHORIZED);
        let invalid_body = || Response::new(StatusCode::BAD_REQUEST);
        let too_large = || Response::new(StatusCode::PAYLOAD_TOO_LARGE);

        let Some(verifier) = &self.verifier else {
            return Ok(unauthorized());
        };
        let (parts, mut body) = request.into_http().into_parts();
        let (Some(signature), Some(timestamp)) = (
            single_header(&parts.headers, SIGNATURE),
            single_header(&parts.headers, TIMESTAMP),
        ) else {
            return Ok(unauthorized());
        };

        if body.size_hint().lower() > self.max_body_bytes as u64 {
            return Ok(too_large());
        }
        let mut raw = Vec::new();
        while let Some(frame) = body.frame().await {
            let Ok(frame) = frame else {
                return Ok(invalid_body());
            };
            if let Some(data) = frame.data_ref() {
                if data.len() > self.max_body_bytes - raw.len() {
                    return Ok(too_large());
                }
                raw.extend_from_slice(data);
            }
        }

        let Ok(verified) = verifier.verify(signature, timestamp, &raw) else {
            return Ok(unauthorized());
        };
        match verified.is_ping() {
            Ok(true) => {
                let mut pong = Response::new(r#"{"type":1}"#);
                pong.headers_mut()
                    .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
                Ok(pong)
            }
            Ok(false) => {
                let request = laravel::axum::http::Request::from_parts(parts, Body::from(raw));
                Ok(next.run(Request::from_http(request)).await)
            }
            Err(_) => Ok(invalid_body()),
        }
    }
}

fn single_header<'headers>(headers: &'headers HeaderMap, name: &'static str) -> Option<&'headers str> {
    let values = headers.get_all(name);
    let mut values = values.iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    Some(value)
}
