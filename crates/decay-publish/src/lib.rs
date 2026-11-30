//! The publish worker (D28): bytes, and nothing else.
//!
//! The origin is internet-facing and therefore holds no R2 token. This process is loopback-only, is started and
//! supervised by `decay-origin-service`, and is the one holder of the credential that can write `decay-public`. It
//! knows nothing about accounts, tickets or quota: the origin decides *whether* an object may exist, this decides
//! *whether the bytes are the ones that were promised*.
//!
//! Three facts make an upload trustworthy, and all three are checked before anything is written:
//!
//! - **Length.** `content-length` is compared to the reservation's allowance before the first byte is read, so an
//!   oversize body is refused without being buffered.
//! - **Digest.** The body is hashed while it is read; a body whose SHA-256 is not the name it was sent under is
//!   refused, because an object stored under a hash it does not have is a mirror that can serve different bytes under
//!   the same name.
//! - **Absence.** The object is written with `If-None-Match: *`, so a concurrent identical upload loses cleanly and a
//!   present object is never rewritten. Content addressing makes the second upload the same object; the check makes
//!   that a fact rather than an assumption.
//!
//! The key layout is `objects/<4 hex>/<60 hex>`: the hash's first two bytes are a directory so a listing is bounded,
//! and the rest is the hash, so the name *is* the proof. This is `asset::chunk_object_path`'s split, which is the one a
//! launcher derives its fetch URL with; any other split publishes objects no install can find.

#![forbid(unsafe_code)]

pub mod error;
pub mod object_store;
pub mod sigv4;
pub mod worker;

pub use error::{Error, Result};
pub use object_store::{ObjectOutcome, ObjectStore, R2};
pub use worker::{Caps, Control, supervised_worker, worker};
