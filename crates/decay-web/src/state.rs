//! Shared request state.
//!
//! The concrete type lives in [`crate::app`] next to composition. This module is
//! the stable import path for handlers and tests.
//!
//! @requirements F-01, F-04

pub use crate::app::AppState;
