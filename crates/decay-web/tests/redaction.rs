//! A8: a planted secret must not survive a debug sink.
//!
//! Every credential type is printed here with the same planted value, and the rendered string must not contain it. The
//! audit sink is covered separately in `telemetry::audit`: its payload is scrubbed before hashing, so a token passed by
//! mistake cannot enter the chain.
#![allow(clippy::expect_used)]

use decay_web::auth::device::DeviceCode;
use decay_web::auth::session::SessionToken;
use decay_web::crypto::LocalKey;
use decay_web::data::publish::TicketSigner;
use decay_web::play::LaunchCode;

/// A value valid for every 43-character opaque credential and for a base64url 32-byte key.
const PLANTED: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn absent(rendered: &str) {
    assert!(
        !rendered.contains(PLANTED),
        "the planted token survived a debug sink: {rendered}"
    );
    assert!(
        rendered.contains("redacted"),
        "the sink should say it is redacted, not print an empty value: {rendered}"
    );
}

#[test]
fn a8_a_planted_token_is_caught_in_every_debug_sink() {
    let session = SessionToken::parse(PLANTED).expect("session token");
    absent(&format!("{session:?}"));

    let device = DeviceCode::parse(PLANTED).expect("device code");
    absent(&format!("{device:?}"));

    let launch = LaunchCode::parse(PLANTED).expect("launch code");
    absent(&format!("{launch:?}"));

    let key = LocalKey::parse_encoded(PLANTED).expect("local key");
    absent(&format!("{key:?}"));

    let ticket = TicketSigner::new(LocalKey::parse_encoded(PLANTED).expect("local key"));
    absent(&format!("{ticket:?}"));
}
