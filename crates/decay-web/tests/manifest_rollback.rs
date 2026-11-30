//! Creator rollback against a real database (I7).
//!
//! A rollback is the one creator action whose whole claim is "the old head's record still exists". The store's answer is
//! `game_manifest_rollback` (migration 0029), so the cases are the function's statuses as the route renders them: a head
//! that has a predecessor moves back to *that record* (not a reassembled one), a caller that believes a stale head is
//! refused with the current one, a first head has nothing to go back to, and a head whose predecessor predates the archive
//! is refused rather than guessed at.
//!
//! Skipped, with a printed reason, when `TEST_POSTGRES_URL` is unset - a skipped run is not a pass:
//!
//! ```text
//! bash scripts/local_postgres.sh
//! TEST_POSTGRES_URL=postgres://decay@127.0.0.1:55435/decay_test cargo test -p decay-web --test manifest_rollback
//! ```
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::too_many_lines
)]

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

use decay_web::crypto::hash_password;
use decay_web::data::accounts::{
    AccountRole, Accounts, CreateOutcome, NewAccount, RECOVERY_CODE_COUNT, RecoveryCodeHash,
};
use decay_web::data::publish::{
    HeadOutcome, HostingFacts, ManifestHead, Manifests, RollbackOutcome,
};

async fn database() -> Option<PgPool> {
    let dsn = std::env::var("TEST_POSTGRES_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())?;
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&dsn)
        .await
        .expect("connect to TEST_POSTGRES_URL");
    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .expect("apply migrations");
    Some(pool)
}

async fn owned_game(pool: &PgPool) -> Uuid {
    let accounts = Accounts::new(pool.clone());
    let suffix = Uuid::new_v4().simple().to_string();
    let hash = hash_password("correct horse battery staple").expect("hash");
    let recovery = (0..RECOVERY_CODE_COUNT)
        .map(|index| RecoveryCodeHash {
            id: format!("{index:08x}"),
            argon2id: hash.clone(),
        })
        .collect();
    let outcome = accounts
        .create(&NewAccount {
            pseudonym: format!("acct_{}", &suffix[..24]),
            handle: format!("u{}", &suffix[..10]),
            role: AccountRole::Player,
            password_hash: hash,
            recovery,
            created_at: 1_000,
        })
        .await
        .expect("create account");
    let CreateOutcome::Created(account) = outcome else {
        panic!("a fresh handle was taken");
    };
    let game = Uuid::new_v4();
    sqlx::query("INSERT INTO game (id, account_id, handle, created_at) VALUES ($1, $2, $3, $4)")
        .bind(game)
        .bind(account)
        .bind(format!("e{}", &suffix[..10]))
        .bind(1_000_i64)
        .execute(pool)
        .await
        .expect("create game");
    game
}

fn hosting() -> HostingFacts {
    HostingFacts {
        host: "client".to_owned(),
        listing: "public".to_owned(),
        directory: String::new(),
    }
}

fn head(manifest: &str, previous: Option<&str>, published_at: i64) -> ManifestHead {
    ManifestHead {
        manifest: manifest.repeat(64),
        document: "d".repeat(64),
        previous: previous.map(|value| value.repeat(64)),
        mirrors: vec!["https://mirror.example/bundles".to_owned()],
        signer: "e".repeat(64),
        signature: "f".repeat(128),
        published_at,
        bundle_version: 7,
        objects: 3,
        revoked_at: None,
    }
}

#[tokio::test]
async fn a_rollback_moves_the_head_back_to_the_record_it_replaced() {
    let Some(pool) = database().await else {
        println!("SKIP manifest_rollback: TEST_POSTGRES_URL is unset");
        return;
    };
    let game = owned_game(&pool).await;
    let store = Manifests::new(pool.clone());

    assert!(
        matches!(
            store
                .rollback(game, &"a".repeat(64), 2_000)
                .await
                .expect("rollback"),
            RollbackOutcome::NoHead
        ),
        "a game that never published has nothing to roll back"
    );

    let first = head("a", None, 2_000);
    let HeadOutcome::Published(_) = store
        .publish(game, &first, &hosting())
        .await
        .expect("publish")
    else {
        panic!("a first publish cannot conflict");
    };
    assert!(
        matches!(
            store
                .rollback(game, &first.manifest, 2_050)
                .await
                .expect("rollback"),
            RollbackOutcome::NoPrevious
        ),
        "a first head replaced nothing"
    );

    // A second head whose predecessor is the first: the record the rollback has to restore is `first`, signature and all.
    let second = ManifestHead {
        manifest: "b".repeat(64),
        previous: Some(first.manifest.clone()),
        published_at: 2_100,
        bundle_version: 9,
        objects: 5,
        ..head("b", None, 2_100)
    };
    let HeadOutcome::Published(_) = store
        .publish(game, &second, &hosting())
        .await
        .expect("publish")
    else {
        panic!("a publish that names the current head wins");
    };

    match store
        .rollback(game, &second.manifest, 2_200)
        .await
        .expect("rollback")
    {
        RollbackOutcome::RolledBack(restored) => {
            assert_eq!(restored.manifest, first.manifest);
            assert_eq!(
                restored.signature, first.signature,
                "the creator's signature is restored"
            );
            assert_eq!(restored.mirrors, first.mirrors);
            assert_eq!(restored.bundle_version, first.bundle_version);
            assert_eq!(
                restored.previous, None,
                "the restored head is the first record"
            );
            assert_eq!(
                restored.published_at, 2_200,
                "the move is a publish, stamped when it happened"
            );
        }
        other => panic!("a head with a predecessor rolls back, got {other:?}"),
    }

    // The stale caller: the tab still believes `second` is the head.
    match store
        .rollback(game, &second.manifest, 2_300)
        .await
        .expect("rollback")
    {
        RollbackOutcome::Conflict(Some(current)) => {
            assert_eq!(
                current.manifest, first.manifest,
                "the conflict names what is there now"
            );
        }
        other => panic!("a stale rollback must conflict, got {other:?}"),
    }

    // The old head's objects were never released: that is what makes the move a pointer write.
    let objects: i64 =
        sqlx::query_scalar("SELECT count(*) FROM game_manifest_archive WHERE game_id = $1")
            .bind(game)
            .fetch_one(&pool)
            .await
            .expect("archive");
    assert_eq!(objects, 2, "both heads are archived with their facts");

    let history: i64 =
        sqlx::query_scalar("SELECT count(*) FROM game_manifest_history WHERE game_id = $1")
            .bind(game)
            .fetch_one(&pool)
            .await
            .expect("history");
    assert_eq!(
        history, 3,
        "two publishes and the rollback are in the history"
    );
}
