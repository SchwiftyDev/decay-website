//! Postgres integration tests.
//!
//! They run the real stores against a real database and are skipped, with a printed reason, when
//! `TEST_POSTGRES_URL` is unset. A skipped run is not a pass: `scripts/local_postgres.sh` starts a database and prints
//! the two commands that run these with a DSN. The name deliberately avoids the `DECAY_` prefix, because the server's
//! configuration refuses any `DECAY_` variable it does not know.
//!
//! As in the crate's own test modules, a failed assertion is how these end: `expect` and `panic` are the test's
//! vocabulary, not error handling.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::unwrap_used
)]
//!
//! The migrations are applied by the test itself, so a fresh database is enough; the CLI's `migrate` command and this
//! file share one `_sqlx_migrations` history.

use std::sync::Arc;

use sqlx::postgres::PgPoolOptions;
use sqlx::{Acquire, PgPool};
use uuid::Uuid;

use decay_web::auth::device::{Approval, DeviceRequest, DeviceStore, Poll, Refresh, UserCode};
use decay_web::auth::session::{AuthLevel, AuthMethod, Session, SessionHash, SessionStore};
use decay_web::auth::{DeviceFlow, PgDeviceStore, PgSessionStore};
use decay_web::crypto::{LocalKey, hash_password, verify_password};
use decay_web::data::PgMarket;
use decay_web::data::accounts::{
    AccountRole, Accounts, CreateOutcome, NewAccount, RECOVERY_CODE_COUNT, RecoveryCodeHash,
};
use decay_web::data::analytics::{AnalyticsStore, Daily, PgAnalytics};
use decay_web::data::avatar::{AssetPin, AvatarStore, Look, PgAvatars, SaveOutcome};
use decay_web::data::export::export_account;
use decay_web::data::favourites::Favourites;
use decay_web::data::follows::Follows;
use decay_web::data::friends::{AcceptOutcome, Friends, RequestOutcome};
use decay_web::data::games::{GameCursor, PgGames, playable, visible_to};
use decay_web::data::presence::{Batch, PRESENCE_TTL_SECS, PgPresence, PresenceStore};
use decay_web::data::storage::Storage;
use decay_web::ids::{GameId, Pseudonym};
use decay_web::play::{self, Consume, LaunchCodeStore, LaunchIntent, LaunchTicket, Origin};
use decay_web::play_pg::PgLaunchCodeStore;

async fn database() -> Option<PgPool> {
    let dsn = std::env::var("TEST_POSTGRES_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())?;
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&dsn)
        .await
        .expect("connect to TEST_POSTGRES_URL");
    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .expect("apply migrations");
    Some(pool)
}

/// A database in a schema of this test's own, created here and dropped at the end.
///
/// The DSN a machine usually has points at the database the origin itself serves from, so a fixture that inserts
/// into `public` is a fixture that changes production rows and collides with a parallel run. The migrations are
/// schema-relative, so pointing `search_path` at a fresh schema yields an empty database with the real shape;
/// dropping the schema then leaves nothing behind. The admin pool exists only to create and drop it.
async fn private_database() -> Option<(PgPool, PgPool, String)> {
    let dsn = std::env::var("TEST_POSTGRES_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())?;
    let admin = PgPool::connect(&dsn)
        .await
        .expect("connect to TEST_POSTGRES_URL");
    let schema = format!("t_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .expect("create the test schema");
    let search_path = schema.clone();
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .after_connect(move |connection, _| {
            let search_path = search_path.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path TO {search_path}"))
                    .execute(connection)
                    .await
                    .map(|_| ())
            })
        })
        .connect(&dsn)
        .await
        .expect("connect to the test schema");
    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .expect("apply migrations to the test schema");
    Some((admin, pool, schema))
}

/// Create a throwaway account and return its id and pseudonym. Every run uses fresh values, so tests can share a
/// database without cleaning up first.
async fn account(accounts: &Accounts, at: i64) -> (Uuid, Pseudonym) {
    let suffix = Uuid::new_v4().simple().to_string();
    let pseudonym = format!("acct_{}", &suffix[..24]);
    let handle = format!("u{}", &suffix[..10]);
    let hash = hash_password("correct horse battery staple").expect("hash");
    let recovery = (0..RECOVERY_CODE_COUNT)
        .map(|index| RecoveryCodeHash {
            id: format!("{index:08x}"),
            argon2id: hash.clone(),
        })
        .collect();
    let outcome = accounts
        .create(&NewAccount {
            pseudonym: pseudonym.clone(),
            handle,
            role: AccountRole::Player,
            password_hash: hash,
            recovery,
            created_at: at,
        })
        .await
        .expect("create account");
    let CreateOutcome::Created(id) = outcome else {
        panic!("a fresh handle was taken");
    };
    (id, Pseudonym::parse(&pseudonym).expect("pseudonym"))
}

/// F-27: the list offers visible games only, one game's page reads its live documents, and the
/// moderation rule decides who may see and play it.
#[tokio::test]
async fn f27_games_list_offer_and_hide_by_moderation() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (owner, _) = account(&accounts, 1_000).await;
    let (stranger, _) = account(&accounts, 1_000).await;
    let at = 1_700_000_000_i64;
    let suffix = Uuid::new_v4().simple().to_string();
    let visible = format!("vis-{}", &suffix[..10]);
    let hidden = format!("hid-{}", &suffix[..10]);
    let removed = format!("rem-{}", &suffix[..10]);

    let mut ids = Vec::new();
    for (handle, moderation, account_id) in [
        (visible.as_str(), "visible", owner),
        (hidden.as_str(), "hidden", owner),
        (removed.as_str(), "removed", owner),
    ] {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO game (id, account_id, handle, moderation, created_at, published_at) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(id)
        .bind(account_id)
        .bind(handle)
        .bind(moderation)
        .bind(at)
        .bind((moderation == "visible").then_some(at))
        .execute(&pool)
        .await
        .expect("game");
        ids.push(id);
    }
    let visible_id = ids[0];

    // Two live documents and one released one: the page lists only the live pair, newest first.
    for (digit, bytes, committed, reclaim) in [
        ('a', 100_i64, at, None),
        ('b', 200_i64, at + 60, None),
        ('c', 300_i64, at + 120, Some(at + 180)),
    ] {
        let hash: String = std::iter::repeat_n(digit, 64).collect();
        sqlx::query(
            "INSERT INTO storage_object (game_id, hash, bytes, refcount, committed_at, reclaim_after) \
             VALUES ($1, $2, $3, 1, $4, $5)",
        )
        .bind(visible_id)
        .bind(&hash)
        .bind(bytes)
        .bind(committed)
        .bind(reclaim)
        .execute(&pool)
        .await
        .expect("stored object");
    }

    let store = PgGames::new(pool.clone());
    let detail = store
        .find(&visible)
        .await
        .expect("find")
        .expect("a visible game is readable");
    assert_eq!(detail.account_id, owner);
    assert_eq!(detail.published_ms, Some(at));
    assert_eq!(detail.bytes, 300, "a released object is not counted");
    assert_eq!(detail.documents.len(), 2, "a released object is not listed");
    assert_eq!(detail.documents[0].bytes, 200, "newest first");
    assert_eq!(detail.documents[1].bytes, 100);
    assert!(playable(&detail.moderation));
    assert!(visible_to(&detail.moderation, false));

    let hidden_row = store
        .find(&hidden)
        .await
        .expect("find")
        .expect("a hidden game still has a page for its owner");
    assert_eq!(hidden_row.moderation, "hidden");
    assert!(!visible_to(&hidden_row.moderation, false));
    assert!(visible_to(&hidden_row.moderation, true));
    assert!(!playable(&hidden_row.moderation));
    assert_eq!(hidden_row.account_id, owner);
    assert_ne!(hidden_row.account_id, stranger);

    assert!(
        store.find(&removed).await.expect("find").is_none(),
        "a removed game is not found, even for its owner"
    );
    assert!(store.find("no-such-game").await.expect("find").is_none());

    // A profile lists its owner's visible games, never a hidden or removed one.
    let listed = store.by_owner(owner, 50).await.expect("by owner");
    let listed_names: Vec<&str> = listed.iter().map(|row| row.handle.as_str()).collect();
    assert!(listed_names.contains(&visible.as_str()));
    assert!(!listed_names.contains(&hidden.as_str()));
    assert!(!listed_names.contains(&removed.as_str()));
    assert!(
        store
            .by_owner(stranger, 50)
            .await
            .expect("by owner")
            .iter()
            .all(|row| row.handle != visible),
        "a stranger's profile does not list somebody else's work"
    );

    // The list is visible-only, ascending, and pages through the whole market without repeating a handle.
    let mut after: Option<GameCursor> = None;
    let mut seen: Vec<String> = Vec::new();
    for _ in 0..64 {
        let page = store.page(after.as_ref(), 24).await.expect("page");
        if page.is_empty() {
            break;
        }
        assert!(page.iter().all(|card| card.moderation == "visible"));
        let handles: Vec<String> = page.iter().map(|card| card.handle.clone()).collect();
        let mut sorted = handles.clone();
        sorted.sort();
        assert_eq!(handles, sorted, "handle order");
        let full = page.len() == 24;
        seen.extend(handles);
        if !full {
            break;
        }
        after = page.last().and_then(|card| GameCursor::new(&card.handle));
    }
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), seen.len(), "a cursor never repeats a page");
    assert!(seen.contains(&visible));
    assert!(!seen.contains(&hidden));
    assert!(!seen.contains(&removed));
}

#[tokio::test]
async fn accounts_round_trip_and_a_password_change_replaces_the_credential() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (id, pseudonym) = account(&accounts, 1_000).await;

    let found = accounts
        .find_by_pseudonym(pseudonym.as_str())
        .await
        .expect("lookup")
        .expect("the account exists");
    assert_eq!(found.id, id);
    let stored = accounts
        .credential(id)
        .await
        .expect("credential")
        .expect("hash");
    assert!(verify_password("correct horse battery staple", &stored));

    let replacement = hash_password("a different long password").expect("hash");
    assert!(
        accounts
            .update_credential(id, &replacement, 2_000)
            .await
            .expect("update")
    );
    let stored = accounts
        .credential(id)
        .await
        .expect("credential")
        .expect("hash");
    assert!(verify_password("a different long password", &stored));
    assert!(!verify_password("correct horse battery staple", &stored));

    assert!(
        accounts.delete(id, 3_000).await.expect("delete"),
        "the account row is marked deleted, which releases the handle"
    );
    assert!(
        accounts
            .find_by_pseudonym(pseudonym.as_str())
            .await
            .expect("lookup")
            .is_none(),
        "a deleted account is not found by its pseudonym"
    );
}

#[tokio::test]
async fn an_account_export_carries_owned_rows_and_no_credentials() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (id, _pseudonym) = account(&accounts, 1_000).await;
    let export = export_account(&pool, id, 2_000)
        .await
        .expect("export the account");
    assert_eq!(export["version"], 1);
    let account_id = id.to_string();
    assert_eq!(export["account"]["id"].as_str(), Some(account_id.as_str()));
    assert!(export["account"]["handle"].is_string());
    assert!(export["avatar"].is_null());
    assert_eq!(export["assets"].as_array().map(Vec::len), Some(0));
    assert_eq!(export["favourites"].as_array().map(Vec::len), Some(0));
    assert_eq!(export["friendships"].as_array().map(Vec::len), Some(0));
    let text = export.to_string();
    assert!(!text.contains("$argon2id$"));
    assert!(!text.contains("session_hash"));
    assert!(!text.contains("recovery_code"));
    assert!(!text.contains("account_credential"));
}

#[tokio::test]
async fn sessions_list_only_live_rows_for_one_account() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (_, pseudonym) = account(&accounts, 1_000).await;
    let (_, other) = account(&accounts, 1_000).await;
    let store = PgSessionStore::new(pool.clone());
    let hash = || {
        let mut bytes = [0_u8; 32];
        bytes[..16].copy_from_slice(Uuid::new_v4().as_bytes());
        bytes[16..].copy_from_slice(Uuid::new_v4().as_bytes());
        SessionHash::from_bytes(bytes)
    };
    let live_hash = hash();
    let revoked_hash = hash();
    let expired_hash = hash();
    let foreign_hash = hash();
    let session = |subject: &Pseudonym, issued_at, expires_at, revoked_at| Session {
        subject: subject.clone(),
        auth_level: AuthLevel::Authenticated,
        amr: vec![AuthMethod::Password],
        issued_at,
        expires_at,
        revoked_at,
    };

    for (hash, row) in [
        (&live_hash, session(&pseudonym, 1_000, 5_000, None)),
        (
            &revoked_hash,
            session(&pseudonym, 1_000, 5_000, Some(1_100)),
        ),
        (&expired_hash, session(&pseudonym, 900, 1_500, None)),
        (&foreign_hash, session(&other, 1_000, 5_000, None)),
    ] {
        store.create(hash, &row).await.expect("create session");
    }

    let rows = store
        .list_for(&pseudonym, 2_000)
        .await
        .expect("list sessions");
    assert_eq!(rows.len(), 1, "only the live session of this account");
    assert_eq!(rows[0].0, live_hash);
    assert_eq!(rows[0].1.subject, pseudonym);
}

#[tokio::test]
async fn a_new_accounts_ledger_reads_zero_and_survives_the_round_trip() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (id, _) = account(&accounts, 1_000).await;
    let usage = Storage::new(pool.clone())
        .account_usage(id)
        .await
        .expect("usage");
    assert_eq!(usage.account_committed, 0);
    assert_eq!(usage.account_reserved, 0);
    assert_eq!(usage.account_games, 0);
    assert_eq!(usage.game_objects, 0);
}

// `GET /v1/character` answers `revision: 0` for an account with no look. A store that compares the expected revision
// against `None` makes that answer impossible to save from, so a fresh account conflicts with itself for ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_account_saves_at_the_revision_the_read_endpoint_reports() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (id, _) = account(&accounts, 1_000).await;
    let store = PgAvatars::new(pool.clone());
    let look = Look::new(AssetPin {
        asset: Uuid::new_v4(),
        version: 1,
    });

    let outcome = store.save(id, &look, Some(0), 2_000).await.expect("save");
    match outcome {
        SaveOutcome::Saved {
            revision,
            hash,
            changed,
        } => {
            assert_eq!(revision, 1);
            assert_eq!(hash, look.hash());
            assert!(changed);
        }
        SaveOutcome::Conflict { current } => {
            panic!("a first save conflicted at revision {current}")
        }
    }
}

// Two accounts wearing one look store one look and two pointers, which is what lets the poster cache key on the hash
// instead of on the person.
#[tokio::test]
async fn two_accounts_saving_the_same_bytes_share_one_look_row() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (first_id, _) = account(&accounts, 1_000).await;
    let (second_id, _) = account(&accounts, 1_001).await;
    let store = PgAvatars::new(pool.clone());
    let look = Look::new(AssetPin {
        asset: Uuid::new_v4(),
        version: 1,
    });
    let hash = look.hash();

    for (id, now) in [(first_id, 2_000), (second_id, 2_001)] {
        match store.save(id, &look, None, now).await.expect("save") {
            SaveOutcome::Saved {
                revision,
                hash: saved,
                changed,
            } => {
                assert_eq!(
                    revision, 1,
                    "a look is per account, so both start at revision 1"
                );
                assert_eq!(saved, hash);
                assert!(changed);
            }
            SaveOutcome::Conflict { current } => panic!("a first save conflicted at {current}"),
        }
    }

    let looks: i64 = sqlx::query_scalar("SELECT count(*) FROM avatar_look WHERE hash = $1")
        .bind(&hash)
        .fetch_one(&pool)
        .await
        .expect("count looks");
    assert_eq!(looks, 1, "the same bytes are one stored look");
    let pointers: i64 = sqlx::query_scalar("SELECT count(*) FROM avatar WHERE look_hash = $1")
        .bind(&hash)
        .fetch_one(&pool)
        .await
        .expect("count pointers");
    assert_eq!(pointers, 2, "each account has its own pointer");
}

// A first save has no avatar row to lock, so the store locks the account instead. The test holds that row itself and
// starts both savers while it is held: with the lock they queue on the account and the loser reads the winner's
// revision; without it neither saver waits before reading, both read "no look", and the loser collides on revision 1.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_first_saves_at_revision_zero_leave_one_winner() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (id, _) = account(&accounts, 1_000).await;
    let store = Arc::new(PgAvatars::new(pool.clone()));
    let a = Look::new(AssetPin {
        asset: Uuid::new_v4(),
        version: 1,
    });
    let b = Look::new(AssetPin {
        asset: Uuid::new_v4(),
        version: 1,
    });

    let mut holder = pool
        .acquire()
        .await
        .expect("a connection to hold the account");
    let mut held = holder.begin().await.expect("begin");
    sqlx::query("SELECT 1 FROM account WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *held)
        .await
        .expect("hold the account row");
    let spawn = |look: Look| {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.save(id, &look, Some(0), 4_000).await })
    };
    let first = spawn(a);
    let second = spawn(b);
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    held.rollback().await.expect("release the account row");

    let outcomes = [
        first.await.expect("first task").expect("first save"),
        second.await.expect("second task").expect("second save"),
    ];
    let winners = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, SaveOutcome::Saved { changed: true, .. }))
        .count();
    let conflicts = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, SaveOutcome::Conflict { current: 1 }))
        .count();
    assert_eq!(
        (winners, conflicts),
        (1, 1),
        "one save wins and the other is told the revision it now has"
    );

    let stored = store.load(id).await.expect("load").expect("a saved look");
    let winner = outcomes
        .iter()
        .find_map(|outcome| match outcome {
            SaveOutcome::Saved { hash, .. } => Some(hash.clone()),
            SaveOutcome::Conflict { .. } => None,
        })
        .expect("a winning hash");
    assert_eq!(
        stored.hash, winner,
        "the stored look is the winner's, not the last writer's"
    );
}

// The same race on an existing look: both callers saw revision 1, one write lands as 2 and the other is a conflict.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_saves_at_the_same_existing_revision_leave_one_winner() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (id, _) = account(&accounts, 1_000).await;
    let store = Arc::new(PgAvatars::new(pool.clone()));
    let base = Look::new(AssetPin {
        asset: Uuid::new_v4(),
        version: 1,
    });
    assert!(matches!(
        store.save(id, &base, None, 2_000).await.expect("first"),
        SaveOutcome::Saved { revision: 1, .. }
    ));

    let a = Look::new(AssetPin {
        asset: Uuid::new_v4(),
        version: 1,
    });
    let b = Look::new(AssetPin {
        asset: Uuid::new_v4(),
        version: 1,
    });
    let mut holder = pool
        .acquire()
        .await
        .expect("a connection to hold the account");
    let mut held = holder.begin().await.expect("begin");
    sqlx::query("SELECT 1 FROM account WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *held)
        .await
        .expect("hold the account row");
    let spawn = |look: Look| {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.save(id, &look, Some(1), 4_000).await })
    };
    let first = spawn(a);
    let second = spawn(b);
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    held.rollback().await.expect("release the account row");

    let outcomes = [
        first.await.expect("first task").expect("first save"),
        second.await.expect("second task").expect("second save"),
    ];
    let winners = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, SaveOutcome::Saved { revision: 2, .. }))
        .count();
    let conflicts = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, SaveOutcome::Conflict { current: 2 }))
        .count();
    assert_eq!((winners, conflicts), (1, 1));
}

#[tokio::test]
async fn the_device_flow_round_trips_through_postgres_and_reuse_revokes_the_chain() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (_, pseudonym) = account(&accounts, 1_000).await;

    let store: Arc<dyn DeviceStore> = Arc::new(PgDeviceStore::new(pool.clone()));
    let flow = DeviceFlow::new(
        store,
        LocalKey::parse_encoded(&"A".repeat(43)).expect("key"),
    );
    let now = 1_700_000_000;
    let started = flow
        .start(
            DeviceRequest::parse("studio-pc", "windows").expect("request"),
            now,
        )
        .await
        .expect("start");

    let described = flow
        .describe(&started.user_code, now + 1)
        .await
        .expect("describe")
        .expect("waiting");
    assert_eq!(described.name, "studio-pc");

    assert_eq!(
        flow.approve(&started.user_code, &pseudonym, now + 1)
            .await
            .expect("approve"),
        Approval::Approved
    );
    assert_eq!(
        flow.approve(&started.user_code, &pseudonym, now + 2)
            .await
            .expect("approve"),
        Approval::Unknown,
        "the typed code is spent by the first approval, exactly as in the memory store"
    );

    let Poll::Approved {
        account,
        refresh,
        chain,
    } = flow
        .poll(&started.device_code, now + 6)
        .await
        .expect("poll")
    else {
        panic!("an approved code must be collectable");
    };
    assert_eq!(account, pseudonym);
    assert_eq!(
        flow.account_for_token(refresh.expose(), now + 7)
            .await
            .expect("lookup"),
        Some(pseudonym.clone()),
        "the launcher's chain names its account without rotating"
    );
    assert_eq!(
        flow.poll(&started.device_code, now + 12)
            .await
            .expect("poll"),
        Poll::Unknown,
        "the device code is consumed by collection"
    );

    let Refresh::Rotated(second) = flow
        .refresh(refresh.expose(), now + 100)
        .await
        .expect("refresh")
    else {
        panic!("a first refresh must rotate");
    };
    assert_eq!(
        flow.refresh(refresh.expose(), now + 110)
            .await
            .expect("refresh"),
        Refresh::Idempotent(second.clone()),
        "the grace window returns the same successor"
    );
    assert_eq!(
        flow.refresh(refresh.expose(), now + 200)
            .await
            .expect("refresh"),
        Refresh::Reuse
    );
    assert_eq!(
        flow.chain_account(chain, now + 200)
            .await
            .expect("chain account"),
        None
    );

    let rows = flow.chains_for(&pseudonym).await.expect("chains");
    assert_eq!(rows.len(), 1, "the chain row outlives the revocation");
    assert!(rows[0].1.revoked);
    let pending = flow
        .start(
            DeviceRequest::parse("pending-pc", "linux").expect("request"),
            now + 400,
        )
        .await
        .expect("start");
    flow.approve(&pending.user_code, &pseudonym, now + 401)
        .await
        .expect("approve");
    assert_eq!(
        flow.revoke_all(&pseudonym, now + 402)
            .await
            .expect("revoke"),
        0,
        "the only chain was already revoked by token reuse"
    );
    assert_eq!(
        flow.poll(&pending.device_code, now + 408)
            .await
            .expect("poll"),
        Poll::Unknown,
        "sign-out everywhere spends an approved code that was never collected"
    );

    // Clean up this run's spent codes so repeated runs do not accumulate rows.
    for code in [started.user_code.as_str(), pending.user_code.as_str()] {
        sqlx::query("DELETE FROM device_code WHERE user_code = $1")
            .bind(code)
            .execute(&pool)
            .await
            .expect("cleanup");
    }
}

async fn consume_ticket(
    launch: &dyn LaunchCodeStore,
    game: GameId,
    account: &Pseudonym,
    origin: &Origin,
    at: i64,
) -> LaunchTicket {
    let ticket = play::mint(launch, game, account.clone(), origin, at)
        .await
        .expect("mint");
    assert!(matches!(
        launch
            .consume(&ticket.code, origin, account, at + 1)
            .await
            .expect("consume"),
        Consume::Consumed(_)
    ));
    ticket
}

#[tokio::test]
async fn analytics_rollups_are_owner_scoped_and_ordered() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (account_id, _) = account(&accounts, 1_000).await;
    let game = Uuid::new_v4();
    let handle = format!("g{}", &game.to_string()[..12]);
    sqlx::query("INSERT INTO game (id, account_id, handle, created_at) VALUES ($1, $2, $3, $4)")
        .bind(game)
        .bind(account_id)
        .bind(&handle)
        .bind(1_700_000_000_i64)
        .execute(&pool)
        .await
        .expect("game");

    let store = PgAnalytics::new(pool.clone());
    let owned = store
        .game_for_handle(&handle)
        .await
        .expect("lookup")
        .expect("some");
    assert_eq!(owned.account_id, account_id);
    let identity = GameId::new(game);
    store
        .record(
            identity,
            &Daily {
                day: 1,
                sessions: 2,
                players: 3,
                ..Daily::default()
            },
        )
        .await
        .expect("record");
    store
        .record(
            identity,
            &Daily {
                day: 2,
                sessions: 5,
                players: 9,
                ..Daily::default()
            },
        )
        .await
        .expect("record");
    let days = store.days(identity, 30).await.expect("days");
    assert_eq!(
        days.iter().map(|row| row.day).collect::<Vec<_>>(),
        vec![2, 1],
        "the dashboard reads newest first"
    );

    sqlx::query("DELETE FROM game WHERE id = $1")
        .bind(game)
        .execute(&pool)
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn presence_requires_a_consumed_ticket_and_arbitrates_by_origin_join() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (_, moon) = account(&accounts, 1_000).await;
    let (_, other) = account(&accounts, 1_000).await;
    let launch: Arc<dyn LaunchCodeStore> = Arc::new(PgLaunchCodeStore::new(pool.clone()));
    let store = PgPresence::new(pool.clone());
    let origin = Origin::parse("https://d8.ie").expect("origin");
    let game = GameId::new(Uuid::new_v4());
    let now = 1_700_000_000;
    let session = Uuid::new_v4();

    let unbound = Batch {
        session,
        game,
        region: "eu".to_owned(),
        is_editor: false,
        claims: vec![(Uuid::new_v4(), Some(moon.clone()))],
    };
    let refused = store.upsert(&unbound, now).await.expect("upsert");
    assert_eq!(refused.accepted, 0);
    assert_eq!(
        refused.refused_unbound.len(),
        1,
        "a made-up jti is not a launch"
    );

    let first = consume_ticket(launch.as_ref(), game, &moon, &origin, now).await;

    let stolen = Batch {
        session,
        game,
        region: "eu".to_owned(),
        is_editor: false,
        claims: vec![(first.jti, Some(other.clone()))],
    };
    let refused = store.upsert(&stolen, now + 2).await.expect("upsert");
    assert_eq!(
        refused.refused_unbound.len(),
        1,
        "a ticket authorises its own account"
    );

    let bound = Batch {
        claims: vec![(first.jti, Some(moon.clone()))],
        ..stolen
    };
    let accepted = store.upsert(&bound, now + 2).await.expect("upsert");
    assert_eq!(accepted.accepted, 1);
    let rows = store.for_account(&moon, now + 2).await.expect("read");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].joined_ms,
        (now + 1) * 1_000,
        "the origin's consumed time decides who is newest"
    );

    let second = consume_ticket(launch.as_ref(), game, &moon, &origin, now + 5).await;
    let newer = Batch {
        session: Uuid::new_v4(),
        claims: vec![(second.jti, Some(moon.clone()))],
        ..bound.clone()
    };
    let newer_result = store.upsert(&newer, now + 7).await.expect("upsert");
    assert_eq!(newer_result.accepted, 1);
    let older = Batch {
        claims: vec![(first.jti, Some(moon.clone()))],
        ..bound
    };
    let late = store.upsert(&older, now + 8).await.expect("upsert");
    assert_eq!(late.accepted, 0);
    assert_eq!(
        late.refused_older,
        vec![moon.clone()],
        "an older join is refused, not merged"
    );

    let expired = store
        .for_account(&moon, now + 7 + PRESENCE_TTL_SECS)
        .await
        .expect("read");
    assert_eq!(expired.len(), 0, "a heartbeat that stopped is not live");
    let removed = store
        .remove(Uuid::new_v4(), std::slice::from_ref(&moon), now)
        .await
        .expect("remove");
    assert_eq!(removed, 0, "a leaving batch removes only its own session");

    sqlx::query("DELETE FROM presence WHERE account_pseudonym IN ($1, $2)")
        .bind(moon.as_str())
        .bind(other.as_str())
        .execute(&pool)
        .await
        .expect("cleanup presence");
    sqlx::query("DELETE FROM launch_code WHERE account_pseudonym IN ($1, $2)")
        .bind(moon.as_str())
        .bind(other.as_str())
        .execute(&pool)
        .await
        .expect("cleanup launches");
}

#[tokio::test]
async fn launch_codes_are_account_bound_durable_and_single_use() {
    let Some((admin, pool, schema)) = private_database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let (_, alice) = account(&accounts, 1_000).await;
    let (_, bob) = account(&accounts, 1_000).await;
    let store: Arc<dyn LaunchCodeStore> = Arc::new(PgLaunchCodeStore::new(pool.clone()));
    let origin = Origin::parse("https://d8.ie").expect("origin");
    let game = GameId::new(Uuid::new_v4());
    let now = 1_700_000_000;

    let ticket = play::mint(store.as_ref(), game, alice.clone(), &origin, now)
        .await
        .expect("mint");
    assert_eq!(
        store
            .consume(&ticket.code, &origin, &bob, now + 1)
            .await
            .expect("consume"),
        Consume::Mismatch,
        "another account is refused without burning the code"
    );
    let Consume::Consumed(intent) = store
        .consume(&ticket.code, &origin, &alice, now + 2)
        .await
        .expect("consume")
    else {
        panic!("the rightful account consumes it");
    };
    assert_eq!(intent.account, alice);
    assert_eq!(intent.game, game);
    // G5's rule, which the trait documents: a launcher that redeemed a code and lost the response retries with the
    // same code and must be told the launch it already made. The code is still single-use in the only way that
    // matters - a second account cannot redeem it (the mismatch above) and the intent is the *same* `jti`, not a
    // second launch - so the assertion is on the identity of the intent rather than on the word `Unknown`.
    assert_eq!(
        store
            .consume(&ticket.code, &origin, &alice, now + 3)
            .await
            .expect("consume"),
        Consume::Consumed(LaunchIntent {
            game,
            account: alice.clone(),
            jti: ticket.jti,
        }),
        "a retry by its owner gets the same intent, not a second launch"
    );

    let stored: Option<Uuid> =
        sqlx::query_scalar("SELECT consumed_jti FROM launch_code WHERE code_hash = $1")
            .bind(ticket.code.hash().as_slice())
            .fetch_one(&pool)
            .await
            .expect("row");
    assert_eq!(
        stored,
        Some(ticket.jti),
        "the exchange records the launch identity the shard will see"
    );

    let expired = play::mint(store.as_ref(), game, alice.clone(), &origin, now - 120)
        .await
        .expect("mint");
    assert_eq!(
        store
            .consume(&expired.code, &origin, &alice, now)
            .await
            .expect("consume"),
        Consume::Expired
    );
    assert_eq!(
        store
            .consume(&expired.code, &origin, &alice, now)
            .await
            .expect("consume"),
        Consume::Unknown,
        "an expired code is cleared rather than left to answer expired forever"
    );

    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .expect("drop the test schema");
    admin.close().await;
}

#[tokio::test]
async fn a_user_code_is_refused_before_storage_when_it_is_not_one() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let store: Arc<dyn DeviceStore> = Arc::new(PgDeviceStore::new(pool));
    let flow = DeviceFlow::new(
        store,
        LocalKey::parse_encoded(&"A".repeat(43)).expect("key"),
    );
    let wrong = UserCode::parse("ABCD-EFGH").expect("shape");
    assert_eq!(
        flow.approve(&wrong, &Pseudonym::parse("moon").expect("pseudonym"), 1_000)
            .await
            .expect("approve"),
        Approval::Unknown
    );
}

#[tokio::test]
async fn erasing_an_account_removes_its_rows_and_releases_the_provider_subject() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let now = 1_700_000_000_i64;
    let suffix = Uuid::new_v4().simple().to_string();
    let subject = format!("discord-subject-{}", &suffix[..12]);
    let pseudonym = format!("acct_{}", &suffix[..24]);
    let id = accounts
        .create_identity_account(&pseudonym, "discord", &subject, now)
        .await
        .expect("create identity account");

    // A session is the one row a foreign key cannot reach: its subject is text. The column wants a 32-byte
    // digest, not the 16 bytes a UUID is.
    let mut session_hash = [0_u8; 32];
    session_hash[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    session_hash[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    sqlx::query(
        "INSERT INTO web_session (session_hash, subject_pseudonym, auth_level, issued_at, expires_at) \
         VALUES ($1, $2, 'authenticated', $3, $4)",
    )
    .bind(session_hash.as_slice())
    .bind(&pseudonym)
    .bind(now)
    .bind(now + 3_600)
    .execute(&pool)
    .await
    .expect("session row");

    assert!(accounts.erase(id, now).await.expect("erase"));

    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM account WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .expect("count account");
    assert_eq!(left, 0, "the account row is gone, not tombstoned");
    let sessions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM web_session WHERE subject_pseudonym = $1")
            .bind(&pseudonym)
            .fetch_one(&pool)
            .await
            .expect("count sessions");
    assert_eq!(sessions, 0, "the session text is not left behind");
    let identities: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM account_identity WHERE provider = 'discord' AND subject = $1",
    )
    .bind(&subject)
    .fetch_one(&pool)
    .await
    .expect("count identities");
    assert_eq!(identities, 0, "the identity link went with the account");

    // The point of the hard delete: the same provider subject can sign in again.
    let second = format!("acct_{}", &Uuid::new_v4().simple().to_string()[..24]);
    let again = accounts
        .create_identity_account(&second, "discord", &subject, now)
        .await
        .expect("re-create the same subject");
    assert_ne!(again, id);
    assert!(
        !accounts
            .erase(Uuid::new_v4(), now)
            .await
            .expect("erase what is not there"),
        "an unknown id removes nothing"
    );
}

/// Every single-column foreign key in the schema, as `(child, column, parent, parent column)`. Asking the market
/// rather than a hand-written list is what makes the erasure drill a gate: a table added later with no delete rule is
/// covered without editing this file.
async fn foreign_keys(pool: &PgPool) -> Vec<(String, String, String, String)> {
    sqlx::query_as::<_, (String, String, String, String)>(
        "SELECT con.conrelid::regclass::text, a.attname, con.confrelid::regclass::text, p.attname \
           FROM pg_constraint con \
           JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = con.conkey[1] \
           JOIN pg_attribute p ON p.attrelid = con.confrelid AND p.attnum = con.confkey[1] \
          WHERE con.contype = 'f' AND array_length(con.conkey, 1) = 1 \
          ORDER BY 1, 2",
    )
    .fetch_all(pool)
    .await
    .expect("read the schema's foreign keys")
}

#[tokio::test]
async fn f23_erasing_an_account_leaves_no_owned_rows_and_no_orphans() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let at = 1_700_000_000_i64;
    let (id, pseudonym) = account(&accounts, at).await;
    let (other, _) = account(&accounts, at).await;
    let handle = handle_of(&pool, id).await;

    // A look only this account wears, and one the surviving account also wears: erasing must release the first and
    // leave the second alone, because the bytes are shared rather than owned.
    let private_look = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let shared_look = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    for hash in [&private_look, &shared_look] {
        sqlx::query("INSERT INTO avatar_look (hash, bytes, created_at) VALUES ($1, '{}', $2)")
            .bind(hash)
            .bind(at)
            .execute(&pool)
            .await
            .expect("look row");
    }
    for (owner, hash) in [(&id, &private_look), (&other, &shared_look)] {
        sqlx::query(
            "INSERT INTO avatar (account_id, look_hash, revision, updated_at) VALUES ($1, $2, 1, $3)",
        )
        .bind(*owner)
        .bind(hash)
        .bind(at)
        .execute(&pool)
        .await
        .expect("avatar row");
    }
    sqlx::query(
        "INSERT INTO avatar_revision (account_id, revision, look_hash, created_at) \
         VALUES ($1, 2, $2, $3)",
    )
    .bind(id)
    .bind(&shared_look)
    .bind(at)
    .execute(&pool)
    .await
    .expect("avatar revision");
    sqlx::query(
        "INSERT INTO avatar_preset (id, account_id, name, look_hash, visibility, created_at) \
         VALUES ($1, $2, 'Saved', $3, 'private', $4)",
    )
    .bind(Uuid::new_v4())
    .bind(id)
    .bind(&shared_look)
    .bind(at)
    .execute(&pool)
    .await
    .expect("avatar preset");

    let subject = format!("discord-{}", Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO account_identity (provider, subject, account_id, created_at) \
         VALUES ('discord', $1, $2, $3)",
    )
    .bind(&subject)
    .bind(id)
    .bind(at)
    .execute(&pool)
    .await
    .expect("identity");

    // The asset spine: one content object, two assets, a version, a dependency and a retired slug.
    let content = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO content_object (hash, bytes, refcount, committed_at) VALUES ($1, 1024, 1, $2)",
    )
    .bind(&content)
    .bind(at)
    .execute(&pool)
    .await
    .expect("content object");
    let asset = published_asset(&pool, id, at).await;
    let dependency = published_asset(&pool, id, at + 1).await;
    sqlx::query(
        "INSERT INTO asset_version (asset_id, version, content_hash, bytes, created_at) \
         VALUES ($1, 1, $2, 1024, $3)",
    )
    .bind(asset)
    .bind(&content)
    .bind(at)
    .execute(&pool)
    .await
    .expect("asset version");
    sqlx::query(
        "INSERT INTO asset_dependency (asset_id, depends_on, mode, version_range, created_at) \
         VALUES ($1, $2, 'linked', '^1', $3)",
    )
    .bind(asset)
    .bind(dependency)
    .bind(at)
    .execute(&pool)
    .await
    .expect("dependency");
    sqlx::query(
        "INSERT INTO asset_slug_history (account_id, slug, asset_id, retired_at) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(format!("old-{}", &Uuid::new_v4().simple().to_string()[..8]))
    .bind(asset)
    .bind(at)
    .execute(&pool)
    .await
    .expect("slug history");

    // An game, its stored object and an uncommitted reservation against it.
    let game = Uuid::new_v4();
    sqlx::query("INSERT INTO game (id, account_id, handle, created_at) VALUES ($1, $2, $3, $4)")
        .bind(game)
        .bind(id)
        .bind(&handle)
        .bind(at)
        .execute(&pool)
        .await
        .expect("game");
    sqlx::query(
        "INSERT INTO storage_object (game_id, hash, bytes, committed_at) VALUES ($1, $2, 2048, $3)",
    )
    .bind(game)
    .bind(&content)
    .bind(at)
    .execute(&pool)
    .await
    .expect("storage object");
    sqlx::query(
        "INSERT INTO storage_reservation \
           (id, account_id, game_id, hash, bytes, window_start, created_at) \
         VALUES ($1, $2, $3, $4, 512, $5, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(id)
    .bind(game)
    .bind(&content)
    .bind(at)
    .execute(&pool)
    .await
    .expect("reservation");

    // Both directions of the social graph, plus one favourite.
    sqlx::query(
        "INSERT INTO friendship (requester, addressee, state, created_at, updated_at) \
         VALUES ($1, $2, 'pending', $3, $3)",
    )
    .bind(id)
    .bind(other)
    .bind(at)
    .execute(&pool)
    .await
    .expect("friendship");
    sqlx::query("INSERT INTO follow (follower, followed, created_at) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(other)
        .bind(at)
        .execute(&pool)
        .await
        .expect("follow");
    sqlx::query("INSERT INTO favourite (account, asset, created_at) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(dependency)
        .bind(at)
        .execute(&pool)
        .await
        .expect("favourite");

    // The text-referenced rows (session, chains, codes, presence) and the number move that used to block erasure.
    let mut session_hash = [0_u8; 32];
    session_hash[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    session_hash[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    sqlx::query(
        "INSERT INTO web_session \
           (session_hash, subject_pseudonym, auth_level, issued_at, expires_at) \
         VALUES ($1, $2, 'authenticated', $3, $4)",
    )
    .bind(session_hash.as_slice())
    .bind(pseudonym.as_str())
    .bind(at)
    .bind(at + 3_600)
    .execute(&pool)
    .await
    .expect("session");
    sqlx::query(
        "INSERT INTO device_chain (id, account_pseudonym, created_at, last_rotation) \
         VALUES ($1, $2, $3, $3)",
    )
    .bind(Uuid::new_v4())
    .bind(pseudonym.as_str())
    .bind(at)
    .execute(&pool)
    .await
    .expect("device chain");
    sqlx::query(
        "INSERT INTO device_code \
           (id, code_hash, user_code, device_name, platform, created_at, expires_at, \
            approved_account, approved_at) \
         VALUES ($1, $2, $3, 'Editor', 'windows', $4, $5, $6, $4)",
    )
    .bind(Uuid::new_v4())
    .bind([7_u8; 32].as_slice())
    .bind(Uuid::new_v4().simple().to_string()[..8].to_uppercase())
    .bind(at)
    .bind(at + 600)
    .bind(pseudonym.as_str())
    .execute(&pool)
    .await
    .expect("device code");
    sqlx::query(
        "INSERT INTO launch_code \
           (code_hash, account_pseudonym, game, origin, jti, created_at, expires_at) \
         VALUES ($1, $2, $3, 'https://d8.ie', $4, $5, $6)",
    )
    .bind([9_u8; 32].as_slice())
    .bind(pseudonym.as_str())
    .bind(game)
    .bind(Uuid::new_v4())
    .bind(at)
    .bind(at + 600)
    .execute(&pool)
    .await
    .expect("launch code");
    sqlx::query(
        "INSERT INTO presence \
           (account_pseudonym, game, session, region, is_editor, joined_ms, expires_at) \
         VALUES ($1, $2, $3, 'local', false, $4, $5)",
    )
    .bind(pseudonym.as_str())
    .bind(game)
    .bind(Uuid::new_v4())
    .bind(at * 1_000)
    .bind(at + 60)
    .execute(&pool)
    .await
    .expect("presence");
    let old_number: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(old_number), 8000000000) + 1 FROM user_number_redirect",
    )
    .fetch_one(&pool)
    .await
    .expect("pick an unused number");
    sqlx::query(
        "INSERT INTO user_number_redirect \
           (old_number, old_handle, new_number, account_id, moved_at) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(old_number)
    .bind(format!("old{old_number}"))
    .bind(old_number + 1)
    .bind(id)
    .bind(at)
    .execute(&pool)
    .await
    .expect("number redirect");

    assert!(
        accounts.erase(id, at + 10).await.expect("erase"),
        "an account that moved number is erased like any other"
    );

    let keys = foreign_keys(&pool).await;
    assert!(
        keys.len() >= 15,
        "the market must name the account's references, not an empty list"
    );
    for (table, column, _, _) in &keys {
        let named: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM \"{table}\" WHERE \"{column}\"::text = $1"
        ))
        .bind(id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count rows naming the erased account");
        assert_eq!(named, 0, "{table}.{column} still names the erased account");
    }
    let sessions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM web_session WHERE subject_pseudonym = $1")
            .bind(pseudonym.as_str())
            .fetch_one(&pool)
            .await
            .expect("count sessions");
    assert_eq!(sessions, 0, "the session text is not left behind");

    // Content-addressed rows are released, not deleted: the erasure starts a window rather than destroying bytes.
    let released: Option<i64> =
        sqlx::query_scalar("SELECT reclaim_after FROM content_object WHERE hash = $1")
            .bind(&content)
            .fetch_one(&pool)
            .await
            .expect("read the content window");
    let released = released.expect("the erased account's content object is released");
    let private_released: Option<i64> =
        sqlx::query_scalar("SELECT reclaim_after FROM avatar_look WHERE hash = $1")
            .bind(&private_look)
            .fetch_one(&pool)
            .await
            .expect("read the private look window");
    assert!(
        private_released.is_some(),
        "the look only this account wore is releasable"
    );
    let shared_released: Option<i64> =
        sqlx::query_scalar("SELECT reclaim_after FROM avatar_look WHERE hash = $1")
            .bind(&shared_look)
            .fetch_one(&pool)
            .await
            .expect("read the shared look window");
    assert!(
        shared_released.is_none(),
        "a look another account still wears is not scheduled for deletion"
    );

    let swept: i64 = sqlx::query_scalar("SELECT content_object_sweep($1)")
        .bind(released)
        .fetch_one(&pool)
        .await
        .expect("sweep the content object");
    assert!(swept >= 1, "the row is gone once its window closes");
    let content_left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM content_object WHERE hash = $1")
            .bind(&content)
            .fetch_one(&pool)
            .await
            .expect("count content objects");
    assert_eq!(content_left, 0);

    // Nothing in the schema may be left pointing at a row that no longer exists.
    for (child, column, parent, parent_column) in foreign_keys(&pool).await {
        let orphans: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM \"{child}\" c WHERE c.\"{column}\" IS NOT NULL \
             AND NOT EXISTS (SELECT 1 FROM \"{parent}\" p WHERE p.\"{parent_column}\" = c.\"{column}\")"
        ))
        .fetch_one(&pool)
        .await
        .expect("count orphans");
        assert_eq!(
            orphans, 0,
            "{child}.{column} -> {parent}.{parent_column} is left with orphans"
        );
    }
}

#[tokio::test]
async fn f23_retention_sweep_removes_rows_past_their_window() {
    let Some(pool) = database().await else {
        eprintln!("skipped: TEST_POSTGRES_URL is not set");
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let at = 1_700_000_000_i64;
    let (id, pseudonym) = account(&accounts, at).await;
    let handle = handle_of(&pool, id).await;
    let hash = || format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let digest = || {
        let mut bytes = [0_u8; 32];
        bytes[..16].copy_from_slice(Uuid::new_v4().as_bytes());
        bytes[16..].copy_from_slice(Uuid::new_v4().as_bytes());
        bytes
    };

    // A look whose last reference went at `at`, and one an account still wears.
    let stale_look = hash();
    let worn_look = hash();
    sqlx::query(
        "INSERT INTO avatar_look (hash, bytes, created_at, reclaim_after) VALUES ($1, '{}', $2, $2)",
    )
    .bind(&stale_look)
    .bind(at)
    .execute(&pool)
    .await
    .expect("stale look");
    sqlx::query("INSERT INTO avatar_look (hash, bytes, created_at) VALUES ($1, '{}', $2)")
        .bind(&worn_look)
        .bind(at)
        .execute(&pool)
        .await
        .expect("worn look");
    sqlx::query(
        "INSERT INTO avatar (account_id, look_hash, revision, updated_at) VALUES ($1, $2, 1, $3)",
    )
    .bind(id)
    .bind(&worn_look)
    .bind(at)
    .execute(&pool)
    .await
    .expect("avatar");

    // A content object whose last version went, and a stored object that reached zero references.
    let content = hash();
    sqlx::query(
        "INSERT INTO content_object (hash, bytes, refcount, committed_at, reclaim_after) \
         VALUES ($1, 1024, 0, $2, $2)",
    )
    .bind(&content)
    .bind(at)
    .execute(&pool)
    .await
    .expect("content object");
    let game = Uuid::new_v4();
    sqlx::query("INSERT INTO game (id, account_id, handle, created_at) VALUES ($1, $2, $3, $4)")
        .bind(game)
        .bind(id)
        .bind(&handle)
        .bind(at)
        .execute(&pool)
        .await
        .expect("game");
    sqlx::query(
        "INSERT INTO storage_object \
           (game_id, hash, bytes, refcount, committed_at, reclaim_after) \
         VALUES ($1, $2, 2048, 0, $3, $3)",
    )
    .bind(game)
    .bind(hash())
    .bind(at)
    .execute(&pool)
    .await
    .expect("stored object");

    // Two sessions that can never authenticate again, one that still can, and a code and heartbeat that lapsed.
    let expired = digest();
    let revoked = digest();
    let live = digest();
    sqlx::query(
        "INSERT INTO web_session \
           (session_hash, subject_pseudonym, auth_level, issued_at, expires_at) \
         VALUES ($1, $2, 'authenticated', $3, $4)",
    )
    .bind(expired.as_slice())
    .bind(pseudonym.as_str())
    .bind(at - 3_600)
    .bind(at)
    .execute(&pool)
    .await
    .expect("expired session");
    sqlx::query(
        "INSERT INTO web_session \
           (session_hash, subject_pseudonym, auth_level, issued_at, expires_at, revoked_at) \
         VALUES ($1, $2, 'authenticated', $3, $4, $3)",
    )
    .bind(revoked.as_slice())
    .bind(pseudonym.as_str())
    .bind(at)
    .bind(at + 3_600)
    .execute(&pool)
    .await
    .expect("revoked session");
    sqlx::query(
        "INSERT INTO web_session \
           (session_hash, subject_pseudonym, auth_level, issued_at, expires_at) \
         VALUES ($1, $2, 'authenticated', $3, $4)",
    )
    .bind(live.as_slice())
    .bind(pseudonym.as_str())
    .bind(at - 60)
    .bind(at + 3_600)
    .execute(&pool)
    .await
    .expect("live session");

    sqlx::query(
        "INSERT INTO device_code \
           (id, code_hash, user_code, device_name, platform, created_at, expires_at) \
         VALUES ($1, $2, $3, 'Editor', 'windows', $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind([3_u8; 32].as_slice())
    .bind(Uuid::new_v4().simple().to_string()[..8].to_uppercase())
    .bind(at - 600)
    .bind(at)
    .execute(&pool)
    .await
    .expect("expired device code");
    sqlx::query(
        "INSERT INTO launch_code \
           (code_hash, account_pseudonym, game, origin, jti, created_at, expires_at) \
         VALUES ($1, $2, $3, 'https://d8.ie', $4, $5, $6)",
    )
    .bind([5_u8; 32].as_slice())
    .bind(pseudonym.as_str())
    .bind(game)
    .bind(Uuid::new_v4())
    .bind(at - 600)
    .bind(at)
    .execute(&pool)
    .await
    .expect("expired launch code");
    sqlx::query(
        "INSERT INTO presence \
           (account_pseudonym, game, session, region, is_editor, joined_ms, expires_at) \
         VALUES ($1, $2, $3, 'local', false, $4, $5)",
    )
    .bind(pseudonym.as_str())
    .bind(game)
    .bind(Uuid::new_v4())
    .bind(at * 1_000)
    .bind(at)
    .execute(&pool)
    .await
    .expect("lapsed presence");

    let db = decay_web::data::Db::from_pool(pool.clone());
    let swept = decay_web::maintenance::sweep_once(&db, at)
        .await
        .expect("run one retention pass");
    assert!(swept.looks >= 1, "the unreferenced look came due");
    assert!(swept.contents >= 1, "the unreferenced content came due");
    assert!(
        swept.objects >= 1,
        "the unreferenced stored object came due"
    );
    assert!(swept.sessions >= 2, "expired and revoked sessions go");
    assert!(swept.codes >= 2, "expired device and launch codes go");
    assert!(swept.presence >= 1, "a lapsed heartbeat is not presence");

    let remaining = |table: &str, column: &str, value: &str| {
        let pool = pool.clone();
        let table = table.to_owned();
        let column = column.to_owned();
        let value = value.to_owned();
        async move {
            let sql = format!("SELECT count(*) FROM \"{table}\" WHERE \"{column}\"::text = $1");
            sqlx::query_scalar::<_, i64>(&sql)
                .bind(value)
                .fetch_one(&pool)
                .await
                .expect("count remaining rows")
        }
    };
    assert_eq!(remaining("avatar_look", "hash", &stale_look).await, 0);
    assert_eq!(
        remaining("avatar_look", "hash", &worn_look).await,
        1,
        "a look somebody still wears is never swept"
    );
    assert_eq!(remaining("content_object", "hash", &content).await, 0);
    assert_eq!(
        remaining("web_session", "subject_pseudonym", pseudonym.as_str()).await,
        1,
        "only the session that can still authenticate survives"
    );
    let live_hash: Vec<u8> = live.to_vec();
    let survived: i64 =
        sqlx::query_scalar("SELECT count(*) FROM web_session WHERE session_hash = $1")
            .bind(live_hash)
            .fetch_one(&pool)
            .await
            .expect("count live session");
    assert_eq!(survived, 1);
    let codes: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM device_code WHERE code_hash = $1) \
              + (SELECT count(*) FROM launch_code WHERE code_hash = $2)",
    )
    .bind([3_u8; 32].as_slice())
    .bind([5_u8; 32].as_slice())
    .fetch_one(&pool)
    .await
    .expect("count codes");
    assert_eq!(codes, 0, "expired codes are gone, not filtered forever");
    let heartbeats: i64 = sqlx::query_scalar("SELECT count(*) FROM presence WHERE game = $1")
        .bind(game)
        .fetch_one(&pool)
        .await
        .expect("count presence");
    assert_eq!(heartbeats, 0);
}

#[tokio::test]
async fn f04_profiles_are_numbered_in_creation_order() {
    let Some(pool) = database().await else {
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let at = 1_700_000_000;
    let (first_id, _) = account(&accounts, at).await;
    let (second_id, _) = account(&accounts, at + 1).await;

    let first = accounts
        .find_by_id(first_id)
        .await
        .expect("first lookup")
        .expect("first row");
    let second = accounts
        .find_by_id(second_id)
        .await
        .expect("second lookup")
        .expect("second row");
    assert!(first.user_number > 0, "a number is assigned at creation");
    assert!(
        second.user_number > first.user_number,
        "numbers follow creation order"
    );

    let by_number = accounts
        .find_by_number(second.user_number)
        .await
        .expect("lookup by number")
        .expect("the profile route finds the account");
    assert_eq!(by_number.id, second_id);
    assert_eq!(by_number.handle, second.handle);

    // A deleted account leaves a gap, never a re-used number.
    assert!(accounts.erase(second_id, at + 2).await.expect("erase"));
    assert!(
        accounts
            .find_by_number(second.user_number)
            .await
            .expect("lookup after erase")
            .is_none(),
        "the number no longer resolves to a live account"
    );
}

async fn handle_of(pool: &PgPool, id: Uuid) -> String {
    sqlx::query_scalar("SELECT handle FROM account WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("read handle")
}

#[tokio::test]
async fn d9_a_reciprocal_request_is_an_acceptance() {
    let Some(pool) = database().await else {
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let at = 1_700_000_000;
    let (first, _) = account(&accounts, at).await;
    let (second, _) = account(&accounts, at + 1).await;
    let first_handle = handle_of(&pool, first).await;
    let second_handle = handle_of(&pool, second).await;
    let friends = Friends::new(pool.clone());

    assert_eq!(
        friends
            .request(first, &second_handle, at + 2)
            .await
            .expect("request"),
        RequestOutcome::Pending,
        "the first ask is pending"
    );
    assert_eq!(
        friends
            .request(first, &second_handle, at + 3)
            .await
            .expect("ask twice"),
        RequestOutcome::AlreadyPending,
        "asking again changes nothing and says so"
    );
    assert_eq!(
        friends
            .request(second, &first_handle, at + 4)
            .await
            .expect("ask back"),
        RequestOutcome::Accepted,
        "the person who was asked asking back makes them friends"
    );
    assert_eq!(
        friends
            .request(first, &second_handle, at + 5)
            .await
            .expect("ask a friend"),
        RequestOutcome::AlreadyFriends
    );

    let list = friends.friends(first).await.expect("friends of first");
    assert_eq!(list.len(), 1, "one row, one friend");
    assert_eq!(list[0].account, second);
    assert!(
        friends.incoming(first).await.expect("incoming").is_empty(),
        "an accepted request is no longer waiting"
    );
}

#[tokio::test]
async fn d9_a_request_names_its_refusal() {
    let Some(pool) = database().await else {
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let at = 1_700_000_000;
    let (mine, _) = account(&accounts, at).await;
    let my_handle = handle_of(&pool, mine).await;
    let friends = Friends::new(pool.clone());

    assert_eq!(
        friends
            .request(mine, &my_handle, at + 1)
            .await
            .expect("ask myself"),
        RequestOutcome::SelfRequest
    );
    assert_eq!(
        friends
            .request(mine, "nobody-has-this", at + 2)
            .await
            .expect("ask nobody"),
        RequestOutcome::UnknownHandle,
        "a handle that names no live account is refused by name, not written"
    );
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM friendship WHERE requester = $1")
        .bind(mine)
        .fetch_one(&pool)
        .await
        .expect("count rows");
    assert_eq!(rows, 0, "no refused request left a row behind");
}

#[tokio::test]
async fn d9_accept_and_remove_are_mutual_and_leave_nothing_behind() {
    let Some(pool) = database().await else {
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let at = 1_700_000_000;
    let (first, _) = account(&accounts, at).await;
    let (second, _) = account(&accounts, at + 1).await;
    let second_handle = handle_of(&pool, second).await;
    let friends = Friends::new(pool.clone());

    friends
        .request(first, &second_handle, at + 2)
        .await
        .expect("request");
    assert_eq!(
        friends.accept(second, first, at + 3).await.expect("accept"),
        AcceptOutcome::Accepted
    );
    assert_eq!(
        friends
            .accept(second, first, at + 4)
            .await
            .expect("accept again"),
        AcceptOutcome::Nothing,
        "accepting twice does not create a second friendship"
    );
    assert_eq!(
        friends.friends(second).await.expect("their list").len(),
        1,
        "the friendship is visible from both sides"
    );

    assert!(friends.remove(second, first).await.expect("remove"));
    assert!(
        friends
            .friends(first)
            .await
            .expect("first after removal")
            .is_empty(),
        "removing from one side removes it from the other"
    );
    assert!(
        !friends.remove(second, first).await.expect("remove twice"),
        "removing what is not there reports that nothing was removed"
    );
}

#[tokio::test]
async fn d9_a_profile_counts_real_friends_and_real_mutuals() {
    let Some(pool) = database().await else {
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let at = 1_700_000_000;
    let (first, _) = account(&accounts, at).await;
    let (second, _) = account(&accounts, at + 1).await;
    let (shared, _) = account(&accounts, at + 2).await;
    let (only_first, _) = account(&accounts, at + 3).await;
    let friends = Friends::new(pool.clone());

    let pair = |asker: Uuid, asked: Uuid, when: i64| {
        let pool = pool.clone();
        async move {
            let asked_handle = handle_of(&pool, asked).await;
            let store = Friends::new(pool);
            store
                .request(asker, &asked_handle, when)
                .await
                .expect("request");
            assert_eq!(
                store.accept(asked, asker, when + 1).await.expect("accept"),
                AcceptOutcome::Accepted
            );
        }
    };
    pair(first, second, at + 10).await;
    pair(first, shared, at + 20).await;
    pair(second, shared, at + 30).await;
    pair(first, only_first, at + 40).await;

    assert_eq!(
        friends.count(first).await.expect("count first"),
        3,
        "first has three accepted friends"
    );
    assert_eq!(
        friends.count(second).await.expect("count second"),
        2,
        "second has the pair and the shared friend"
    );
    assert_eq!(
        friends.mutual(first, second).await.expect("mutual"),
        1,
        "first and second share exactly one friend"
    );
    assert_eq!(
        friends
            .mutual(first, only_first)
            .await
            .expect("mutual pair"),
        0,
        "two friends who share nobody count nobody"
    );
}

#[tokio::test]
async fn d9_following_is_one_edge_and_the_counts_are_real() {
    let Some(pool) = database().await else {
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let at = 1_700_000_000;
    let (me, _) = account(&accounts, at).await;
    let (them, _) = account(&accounts, at + 1).await;
    let follows = Follows::new(pool.clone());

    assert!(follows.follow(me, them, at + 2).await.expect("follow"));
    assert!(
        !follows
            .follow(me, them, at + 3)
            .await
            .expect("follow twice"),
        "following twice writes nothing and says so"
    );
    assert!(follows.is_following(me, them).await.expect("is following"));
    assert_eq!(follows.followers(them).await.expect("their followers"), 1);
    assert_eq!(follows.following(me).await.expect("my following"), 1);

    assert!(
        !follows.follow(me, me, at + 4).await.expect("self follow"),
        "nobody follows themselves"
    );
    assert_eq!(
        follows.followers(me).await.expect("my own followers"),
        0,
        "a refused self follow left no row"
    );

    assert!(follows.unfollow(me, them).await.expect("unfollow"));
    assert!(
        !follows.unfollow(me, them).await.expect("unfollow twice"),
        "unfollowing what is not there reports nothing removed"
    );
    assert_eq!(follows.followers(them).await.expect("followers after"), 0);
    assert!(!follows.is_following(me, them).await.expect("still?"));
}

/// Create one published-looking asset owned by `owner`, so a favourite has something real to point at.
async fn published_asset(pool: &PgPool, owner: Uuid, at: i64) -> Uuid {
    published_asset_of_kind(pool, owner, at, "hair").await
}

/// The same, in a named kind, so a dependency can cross kinds.
async fn published_asset_of_kind(pool: &PgPool, owner: Uuid, at: i64, kind: &str) -> Uuid {
    sqlx::query(
        "INSERT INTO asset_kind (kind, manifest_schema, validation_profile, runtime_policy, created_at) \
         VALUES ($1, 'manifest.schema.json', 'wearable', 'static', $2) \
         ON CONFLICT (kind) DO NOTHING",
    )
    .bind(kind)
    .bind(at)
    .execute(pool)
    .await
    .expect("asset kind");
    let id = Uuid::new_v4();
    let slug = format!("a{}", &id.simple().to_string()[..8]);
    sqlx::query(
        "INSERT INTO asset (id, account_id, slug, title, kind, created_at, updated_at) \
         VALUES ($1, $2, $3, 'Wool Cap', $4, $5, $5)",
    )
    .bind(id)
    .bind(owner)
    .bind(slug)
    .bind(kind)
    .bind(at)
    .execute(pool)
    .await
    .expect("asset");
    id
}

#[tokio::test]
async fn d10b_an_asset_names_its_kind_contract_and_its_dependencies() {
    let Some(pool) = database().await else {
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let at = 1_700_000_000;
    let (owner, _) = account(&accounts, at).await;
    let (stranger, _) = account(&accounts, at + 1).await;
    sqlx::query(
        "INSERT INTO asset_kind \
           (kind, capabilities, manifest_schema, validation_profile, runtime_policy, created_at) \
         VALUES ('outfit', ARRAY['fit-surface', 'texture'], 'decay.outfit.v1', 'rig.v2', 'resident', $1) \
         ON CONFLICT (kind) DO UPDATE SET capabilities = EXCLUDED.capabilities",
    )
    .bind(at)
    .execute(&pool)
    .await
    .expect("outfit kind");
    let outfit = published_asset_of_kind(&pool, owner, at + 2, "outfit").await;
    let body = published_asset_of_kind(&pool, owner, at + 3, "hair").await;
    sqlx::query(
        "INSERT INTO asset_dependency (asset_id, depends_on, mode, version_range, created_at) \
         VALUES ($1, $2, 'linked', '^1', $3)",
    )
    .bind(outfit)
    .bind(body)
    .bind(at + 4)
    .execute(&pool)
    .await
    .expect("dependency");
    let market = PgMarket::new(pool.clone());

    let contract = market
        .kind_contract("outfit")
        .await
        .expect("kind contract")
        .expect("outfit row");
    assert_eq!(contract.manifest_schema, "decay.outfit.v1");
    assert!(contract.capabilities.iter().any(|cap| cap == "fit-surface"));
    assert!(
        market
            .kind_contract("absent")
            .await
            .expect("absent kind")
            .is_none(),
        "an unregistered kind is named, not invented"
    );

    let dependencies = market
        .dependencies(outfit, Some(owner))
        .await
        .expect("dependencies");
    assert_eq!(dependencies.len(), 1);
    assert_eq!(dependencies[0].depends_on, body);
    assert_eq!(dependencies[0].mode, "linked");
    assert_eq!(dependencies[0].version_range, "^1");

    sqlx::query("UPDATE asset SET moderation = 'hidden' WHERE id = $1")
        .bind(body)
        .execute(&pool)
        .await
        .expect("hide");
    assert_eq!(
        market
            .dependencies(outfit, Some(owner))
            .await
            .expect("owner view")
            .len(),
        1,
        "the owner still sees their hidden dependency"
    );
    assert!(
        market
            .dependencies(outfit, Some(stranger))
            .await
            .expect("stranger view")
            .is_empty(),
        "a hidden dependency is not named to a stranger"
    );
}

#[tokio::test]
async fn d10_favourites_are_one_pointer_with_the_markets_visibility() {
    let Some(pool) = database().await else {
        return;
    };
    let accounts = Accounts::new(pool.clone());
    let at = 1_700_000_000;
    let (me, _) = account(&accounts, at).await;
    let (owner, _) = account(&accounts, at + 1).await;
    let asset = published_asset(&pool, owner, at + 2).await;
    let favourites = Favourites::new(pool.clone());

    assert!(favourites.add(me, asset, at + 3).await.expect("save"));
    assert!(
        !favourites.add(me, asset, at + 4).await.expect("save twice"),
        "saving twice writes nothing and says so"
    );
    assert!(favourites.is_favourite(me, asset).await.expect("saved"));
    assert_eq!(favourites.list(me, 10).await.expect("list").len(), 1);
    assert!(
        favourites
            .list(owner, 10)
            .await
            .expect("owner list")
            .is_empty(),
        "the owner did not save it, so it is not in their list"
    );

    assert!(
        !favourites
            .toggle(me, asset, at + 5)
            .await
            .expect("toggle off"),
        "a toggle removes an existing save"
    );
    assert!(!favourites.is_favourite(me, asset).await.expect("gone"));
    assert!(favourites.list(me, 10).await.expect("empty").is_empty());

    assert!(
        favourites
            .toggle(me, asset, at + 6)
            .await
            .expect("toggle on")
    );
    sqlx::query("UPDATE asset SET moderation = 'hidden' WHERE id = $1")
        .bind(asset)
        .execute(&pool)
        .await
        .expect("hide");
    assert!(
        favourites.list(me, 10).await.expect("hidden").is_empty(),
        "a hidden asset is not shown to a stranger who saved it"
    );
    assert!(
        favourites
            .add(owner, asset, at + 7)
            .await
            .expect("owner saves")
    );
    assert_eq!(
        favourites.list(owner, 10).await.expect("owner sees").len(),
        1,
        "the owner still sees their own hidden asset"
    );
}
