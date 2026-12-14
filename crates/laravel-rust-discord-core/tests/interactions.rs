//! Tests for framework-free Discord HTTP interaction verification.

#![cfg(feature = "interactions")]
#![allow(clippy::unwrap_used, reason = "tests fail when fixture setup fails")]

use std::time::Duration;

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use laravel_rust_discord_core::interactions::{InteractionVerifier, InteractionVerifyError as Error};

const NOW: u64 = 1_800_000_000;
const STAMP: &str = "1800000000";
const PING: &[u8] = br#"{"type":1}"#;

fn key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn verifier() -> InteractionVerifier {
    InteractionVerifier::new(&hex(key().verifying_key().as_bytes())).unwrap()
}

fn sign(timestamp: &str, body: &[u8]) -> [u8; 64] {
    key().sign(&[timestamp.as_bytes(), body].concat()).to_bytes()
}

#[test]
fn verifies_the_original_timestamp_and_body_bytes() {
    let timestamp = "01800000000";
    let body = b" { \"type\": 1 }\n";
    let signature = hex(&sign(timestamp, body)).to_uppercase();
    assert!(
        verifier()
            .verify_at(&signature, timestamp, body, NOW)
            .unwrap()
            .is_ping()
            .unwrap()
    );
    for (timestamp, body) in [(STAMP, body.as_slice()), (timestamp, PING), (timestamp, b"\xff")] {
        assert_eq!(
            verifier().verify_at(&signature, timestamp, body, NOW).err(),
            Some(Error::InvalidSignature),
        );
    }
    let different_key = SigningKey::from_bytes(&[8; 32]);
    let wrong_verifier = InteractionVerifier::new(&hex(different_key.verifying_key().as_bytes())).unwrap();
    assert_eq!(
        wrong_verifier
            .verify_at(&signature, "01800000000", body, NOW)
            .err(),
        Some(Error::InvalidSignature),
    );
}

#[test]
fn rejects_malformed_and_weak_keys() {
    let valid_key = hex(key().verifying_key().as_bytes());
    let mut identity = [0; 32];
    identity[0] = 1;
    let mut off_curve = [0; 32];
    off_curve[0] = 2;
    // y = 2^255 - 16 encodes the same point as y = 3 under ZIP-215.
    let mut noncanonical = [0xff; 32];
    noncanonical[0] = 0xf0;
    noncanonical[31] = 0x7f;
    assert!(!VerifyingKey::from_bytes(&noncanonical).unwrap().is_weak());
    for invalid in [
        valid_key[..63].to_owned(),
        format!(" {valid_key}"),
        format!("{}g", &valid_key[..63]),
        hex(&identity),
        hex(&off_curve),
        hex(&noncanonical),
    ] {
        assert_eq!(
            InteractionVerifier::new(&invalid).err(),
            Some(Error::InvalidPublicKey)
        );
    }
}

#[test]
fn rejects_malformed_signatures_and_timestamps() {
    let signature = hex(&sign(STAMP, PING));
    for malformed in [
        signature[..127].to_owned(),
        format!("{signature} "),
        format!("{}z", &signature[..127]),
        format!("{}é", &signature[..126]),
    ] {
        assert_eq!(
            verifier().verify_at(&malformed, STAMP, PING, NOW).err(),
            Some(Error::InvalidSignature),
        );
    }
    for timestamp in [
        "",
        "+1",
        "-1",
        " 1",
        "1\t",
        "1.0",
        "１",
        "000000000000000000000",
        "18446744073709551616",
    ] {
        let offline = verifier().with_max_clock_skew(None);
        assert_eq!(
            offline
                .verify_at(&hex(&sign(timestamp, PING)), timestamp, PING, NOW)
                .err(),
            Some(Error::InvalidTimestamp),
        );
    }
}

#[test]
fn checks_both_sides_of_the_freshness_window() {
    let signature = hex(&sign(STAMP, PING));
    for now in [NOW - 300, NOW + 300] {
        assert!(verifier().verify_at(&signature, STAMP, PING, now).is_ok());
    }
    for now in [NOW - 301, NOW + 301] {
        assert_eq!(
            verifier().verify_at(&signature, STAMP, PING, now).err(),
            Some(Error::TimestampOutsideWindow),
        );
    }
    let exact = verifier().with_max_clock_skew(Some(Duration::ZERO));
    assert!(exact.verify_at(&signature, STAMP, PING, NOW).is_ok());
    assert_eq!(
        exact.verify_at(&signature, STAMP, PING, NOW + 1).err(),
        Some(Error::TimestampOutsideWindow),
    );
    let offline = verifier().with_max_clock_skew(None);
    assert!(offline.verify_at(&signature, STAMP, PING, u64::MAX).is_ok());
    assert!(offline.verify(&signature, STAMP, PING).is_ok());
}

#[test]
fn rejects_bodies_over_the_configured_limit() {
    let signature = hex(&sign(STAMP, PING));
    assert!(
        verifier()
            .with_max_body_bytes(PING.len())
            .verify_at(&signature, STAMP, PING, NOW)
            .is_ok()
    );
    assert_eq!(
        verifier()
            .with_max_body_bytes(PING.len() - 1)
            .verify_at(&signature, STAMP, PING, NOW)
            .err(),
        Some(Error::BodyTooLarge)
    );
}

#[test]
fn rejects_a_signature_with_a_noncanonical_scalar() {
    // Add the Ed25519 subgroup order to the valid signature's scalar. Accepting this equivalent
    // scalar would let someone change a signature without the signing key.
    let order: [u8; 32] = [
        0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
    ];
    let mut signature = sign(STAMP, PING);
    let mut signature_at_order = signature;
    signature_at_order[32..].copy_from_slice(&order);
    assert_eq!(
        verifier()
            .verify_at(&hex(&signature_at_order), STAMP, PING, NOW)
            .err(),
        Some(Error::InvalidSignature),
    );

    let mut carry = 0;
    for (byte, order_byte) in signature[32..].iter_mut().zip(order) {
        let sum = u16::from(*byte) + u16::from(order_byte) + carry;
        *byte = sum as u8;
        carry = sum >> 8;
    }
    assert_eq!(carry, 0);
    assert_eq!(
        verifier().verify_at(&hex(&signature), STAMP, PING, NOW).err(),
        Some(Error::InvalidSignature),
    );
}

#[test]
fn rejects_a_small_order_signature_point() {
    // Valid Ed25519 equation `[S]B == R + [k]A` for `key()` (seed `[7; 32]`), `STAMP`, and `PING`
    // where `R` is the canonical identity point (order 1, small-order) and `S = (k * a) mod L`.
    // Ordinary non-strict Ed25519 verification accepts this signature, while `verify_strict` must
    // reject it.
    let small_order_sig_bytes: [u8; 64] = [
        0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x92, 0xd0,
        0xcb, 0xc9, 0xf7, 0x4e, 0x96, 0xdb, 0x0a, 0xa9, 0x6c, 0x3a, 0xec, 0x1b, 0xb3, 0x7a, 0x88, 0xbf, 0xcb,
        0xd7, 0x0f, 0x32, 0xdc, 0xb2, 0x58, 0x19, 0xe6, 0xf4, 0x6b, 0xcd, 0xfd, 0x06,
    ];
    let dalek_sig = Signature::from_bytes(&small_order_sig_bytes);
    let message = [STAMP.as_bytes(), PING].concat();
    assert!(
        key().verifying_key().verify(&message, &dalek_sig).is_ok(),
        "fixture must pass ordinary Ed25519 verification so it genuinely guards verify_strict"
    );
    assert_eq!(
        verifier()
            .verify_at(&hex(&small_order_sig_bytes), STAMP, PING, NOW)
            .err(),
        Some(Error::InvalidSignature),
    );
}

#[test]
fn recognizes_only_a_top_level_integer_ping_and_rejects_duplicate_members() {
    let check = |body: &[u8]| {
        verifier()
            .verify_at(&hex(&sign(STAMP, body)), STAMP, body, NOW)
            .unwrap()
            .is_ping()
    };
    for body in [
        r#"{"type":1}"#,
        r#"{"ty\u0070e":1,"data":[null,{"type":2},true,-7]}"#,
    ] {
        assert_eq!(check(body.as_bytes()), Ok(true), "{body}");
    }
    for body in [
        r#"{"type":2}"#,
        r#"{"type":1.0}"#,
        r#"{"type":1e0}"#,
        r#"{"type":"1"}"#,
        r#"{"type":true}"#,
        r#"{"data":{"type":1}}"#,
    ] {
        assert_eq!(check(body.as_bytes()), Ok(false), "{body}");
    }
    for body in [
        r#"{"type":1,"type":1}"#,
        r#"{"type":1,"ty\u0070e":2}"#,
        r#"{"type":2,"data":[{"name":"a","na\u006de":"b"}]}"#,
        r#"{"type":1} {"type":2}"#,
        r#"{"type":1,"#,
        r#"[{"type":1}]"#,
        r#"null"#,
    ] {
        assert_eq!(check(body.as_bytes()), Err(Error::InvalidJson), "{body}");
    }
}
