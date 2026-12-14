#![no_main]

use std::sync::LazyLock;

use ed25519_dalek::{Signer, SigningKey};
use laravel_rust_discord_core::interactions::{DEFAULT_MAX_INTERACTION_BODY_BYTES, InteractionVerifier};
use libfuzzer_sys::fuzz_target;

const NOW: u64 = 1_800_000_000;
const STAMP: &str = "1800000000";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

static KEY: LazyLock<SigningKey> = LazyLock::new(|| SigningKey::from_bytes(&[7; 32]));
static VERIFIER: LazyLock<InteractionVerifier> =
    LazyLock::new(|| InteractionVerifier::new(&hex(KEY.verifying_key().as_bytes())).unwrap());

fuzz_target!(|body: &[u8]| {
    if body.len() <= DEFAULT_MAX_INTERACTION_BODY_BYTES {
        let signature = KEY.sign(&[STAMP.as_bytes(), body].concat());
        let verified = VERIFIER
            .verify_at(&hex(&signature.to_bytes()), STAMP, body, NOW)
            .unwrap();
        let _ = verified.is_ping();
    }
});
