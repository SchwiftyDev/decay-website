//! Observability: bounded metrics and a tamper-evident audit chain.
//!
//! @requirements F-16

pub mod audit;
pub mod metrics;

pub use audit::{AuditEntry, AuditInput, AuditStore, MemoryAudit, PgAudit, verify_chain};
pub use metrics::{Metrics, names};
