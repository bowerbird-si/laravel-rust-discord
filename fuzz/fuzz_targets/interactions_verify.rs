#![no_main]

use laravel_rust_discord_core::interactions::InteractionVerifier;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut fields = data.splitn(4, |&byte| byte == b'\n');
    let key = str::from_utf8(fields.next().unwrap_or_default()).unwrap_or_default();
    let signature = str::from_utf8(fields.next().unwrap_or_default()).unwrap_or_default();
    let timestamp = str::from_utf8(fields.next().unwrap_or_default()).unwrap_or_default();
    let body = fields.next().unwrap_or_default();
    if let Ok(verifier) = InteractionVerifier::new(key) {
        let _ = verifier.verify_at(signature, timestamp, body, 1_800_000_000);
    }
});
