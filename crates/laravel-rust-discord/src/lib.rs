//! Rust port of laravel-notification-channels/discord: TODO: one sentence on what laravel-rust-discord does.
//!
//! Upstream: <https://github.com/laravel-notification-channels/discord>
//!
//! ```
//! assert_eq!(laravel_rust_discord::version(), env!("CARGO_PKG_VERSION"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The version of this crate.
///
/// ```
/// assert!(!laravel_rust_discord::version().is_empty());
/// ```
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
