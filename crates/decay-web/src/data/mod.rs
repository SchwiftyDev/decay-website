//! Web-owned persistence.
//!
//! Postgres holds sessions, creator metadata, moderation queues, support
//! records and content metadata. It never holds balances, wallets, inventory or
//! player state. Migrations are embedded and run by a separate credential.
//!
//! @requirements F-09, F-10, F-23

pub mod accounts;
pub mod analytics;
pub mod analytics_bundle;
pub mod avatar;
pub mod budget;
pub mod db;
pub mod export;
pub mod favourites;
pub mod follows;
pub mod friends;
pub mod games;
pub mod idempotency;
pub mod inventory;
pub mod manifest;
pub mod market;
pub mod market_browse;
pub mod outbox;
pub mod presence;
pub mod publish;
pub mod publish_worker;
pub mod schema;
pub mod search;
pub mod storage;

pub use accounts::{
    AccountRole, AccountRow, Accounts, CreateOutcome, NewAccount, RECOVERY_CODE_COUNT,
    RecoveryCode, RecoveryCodeHash, account_key, check_handle, generate_recovery_codes,
};
pub use analytics::{
    AnalyticsStore, Daily, K_ANONYMITY, MAX_DAYS, MemoryAnalytics, OwnedGame, PgAnalytics,
    public_days,
};
pub use analytics_bundle::{
    Event, EventKind, MAX_EVENTS, MAX_SEGMENT_BYTES, Quota, QuotaRefusal, QuotaUsage, Segment,
    admit_quota, consolidate, parse_segment, rollup,
};
pub use avatar::{
    Adjust, AssetPin, AvatarStore, Avatars, Look, LookRefusal, MAX_PRESETS, PgAvatars, Piece,
    Preset, PresetOutcome, PresetVisibility, REVISIONS_KEPT, SaveOutcome, SavedAvatar, Side,
};
pub use budget::{Budget, BudgetTable, Line, REQUIRED_METRICS, Verdict, window_for};
pub use db::Db;
pub use favourites::Favourites;
pub use follows::Follows;
pub use friends::{AcceptOutcome, Friend, Friends, LIST_LIMIT, RequestOutcome};
pub use games::{
    GameCard, GameCursor, GameDetail, GameDocument, OwnerGame, PgGames, handle_ok, playable,
    visible_to,
};
pub use idempotency::{
    BeginOutcome, IdempotencyStore, MemoryIdempotency, PgIdempotency, StoredResponse,
};
pub use market::{
    Asset, AssetVersion, ContentObject, ContentObjects, Custody, License, Market, MarketCursor,
    MarketError, MarketPage, MarketQuery, NewAsset, PgMarket, check_slug,
};
pub use outbox::{MemoryOutbox, NewOutboxEvent, OutboxEvent, OutboxStore, PgOutbox};
pub use presence::{
    BINDING_TTL_SECS, Batch, MAX_BATCH, MemoryPresence, PRESENCE_TTL_SECS, PgPresence, Presence,
    PresenceStore, Upsert,
};
pub use schema::{MIGRATIONS, migration_sql};
pub use storage::{Claim, CommitOutcome, Decision, Limits, Refusal, Reservation, Storage, Usage};
