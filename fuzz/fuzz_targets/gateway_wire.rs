#![no_main]

use std::pin::pin;
use std::task::{Context, Waker};

use laravel_rust_discord::fuzz_gateway_wire;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut parse = pin!(fuzz_gateway_wire(data));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(parse.as_mut().poll(&mut cx).is_ready());
});
