//! Observability: bounded metrics and a tamper-evident audit chain.
//!
//! @requirements F-16

pub mod audit;
pub mod metrics;
pub mod redact;

pub use audit::{AuditEntry, AuditInput, AuditStore, MemoryAudit, PgAudit, verify_chain};
pub use metrics::{Metrics, names};
pub use redact::{REDACTED, scrub, sensitive_key};
