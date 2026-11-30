//! Foundation for the Decay website.
//!
//! The website is a signpost, not a dependency: a running shard never calls it.
//! It is also an ordinary client of the platform. It never owns money, items or
//! player state, and it never holds platform signing keys.
//!
//! This crate deliberately ships no full product surface; the home and profile
//! pages are placeholders. It supplies the seams, invariants and operational
//! envelope that the public pages, account system, creator dashboard, directory,
//! docs and download pages are built on.
//!
//! # Reading order
//!
//! 1. [`config`] - strict input, fail-closed production validation.
//! 2. [`app`] - composition root and request lifecycle.
//! 3. [`http`] - headers, limits, CSRF, request identity.
//! 4. [`auth`] - sessions, authorization tokens, recovery, passwords.
//! 5. [`data`] and [`platform`] - the two systems of record.
//! 6. [`spec`](../spec/requirements.toml) - what this code claims, and its gaps.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented
)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
#![allow(clippy::module_name_repetitions)]
#![warn(missing_docs)]

pub mod app;
pub mod assets;
pub mod auth;
pub mod cli;
pub mod config;
pub mod content;
pub mod crypto;
pub mod data;
pub mod degradation;
pub mod error;
pub mod http;
pub mod i18n;
pub mod ids;
pub mod maintenance;
pub mod pages;
pub mod platform;
pub mod play;
pub mod play_pg;
pub mod publish_supervisor;
pub mod render;
pub mod routes;
pub mod servers;
pub mod shutdown;
pub mod site_capture;
pub mod site_publish;
pub mod state;
pub mod telemetry;
pub mod templates;
pub mod time;

/// Build identifier embedded at compile time.
pub const BUILD_ID: &str = match option_env!("DECAY_BUILD_ID") {
    Some(value) => value,
    None => env!("CARGO_PKG_VERSION"),
};

/// Package version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
