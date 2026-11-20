//! Web-owned persistence.
//!
//! Postgres holds sessions, creator metadata, moderation queues, support
//! records and content metadata. It never holds balances, wallets, inventory or
//! player state. Migrations are embedded and run by a separate credential.
//!
//! @requirements F-09, F-10, F-23

pub mod db;
pub mod idempotency;
pub mod inventory;
pub mod outbox;
pub mod schema;

pub use db::Db;
pub use idempotency::{
    BeginOutcome, IdempotencyStore, MemoryIdempotency, PgIdempotency, StoredResponse,
};
pub use outbox::{MemoryOutbox, NewOutboxEvent, OutboxEvent, OutboxStore, PgOutbox};
pub use schema::{MIGRATIONS, migration_sql};
