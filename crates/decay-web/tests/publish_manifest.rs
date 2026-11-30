//! The publish head against a real database (`R-MANIFEST-PUBLISH`).
//!
//! Compare-and-swap is the whole claim, so the cases are the four a swap has: a first publish, a publish that follows the
//! current head, a publish that names a head somebody else already moved, and a republish of the head that is already
//! there. The history table is the fifth: a head move must leave the previous hash in the record, because that row is why
//! a shard still running the old manifest keeps its bytes.
//!
//! Skipped, with a printed reason, when `TEST_POSTGRES_URL` is unset - a skipped run is not a pass. The migrations are
//! applied by the test itself, so a fresh database is enough:
//!
//! ```text
//! bash scripts/local_postgres.sh
//! TEST_POSTGRES_URL=postgres://decay@127.0.0.1:55435/decay_test cargo test -p decay-web --test publish_manifest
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
use decay_web::data::publish::{HeadOutcome, HostingFacts, ManifestHead, Manifests};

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

/// A throwaway account and one experience of it, so two test runs can share a database.
async fn owned_experience(pool: &PgPool) -> Uuid {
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
    let experience = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO experience (id, account_id, handle, created_at) VALUES ($1, $2, $3, $4)",
    )
    .bind(experience)
    .bind(account)
    .bind(format!("e{}", &suffix[..10]))
    .bind(1_000_i64)
    .execute(pool)
    .await
    .expect("create experience");
    experience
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
    }
}

#[tokio::test]
async fn a_publish_swaps_the_head_and_a_stale_publish_conflicts() {
    let Some(pool) = database().await else {
        println!("SKIP publish_manifest: TEST_POSTGRES_URL is unset");
        return;
    };
    let experience = owned_experience(&pool).await;
    let store = Manifests::new(pool.clone());

    assert!(
        store.head(experience).await.expect("head").is_none(),
        "an experience that has never published has no head"
    );

    let first = head("a", None, 2_000);
    let HeadOutcome::Published(written) = store
        .publish(experience, &first, &HostingFacts::default())
        .await
        .expect("publish")
    else {
        panic!("a first publish cannot conflict");
    };
    assert_eq!(written.manifest, first.manifest);

    let second = head("b", Some("a"), 2_100);
    let HeadOutcome::Published(written) = store
        .publish(experience, &second, &HostingFacts::default())
        .await
        .expect("publish")
    else {
        panic!("a publish that names the current head wins");
    };
    assert_eq!(written.manifest, second.manifest);
    assert_eq!(written.published_at, 2_100);

    // The stale one: it names `a`, which is no longer the head. The conflict carries what is there now, because a rebase
    // needs the hash it is rebasing onto.
    let stale = head("c", Some("a"), 2_200);
    match store
        .publish(experience, &stale, &HostingFacts::default())
        .await
        .expect("publish")
    {
        HeadOutcome::Conflict(Some(current)) => assert_eq!(current.manifest, second.manifest),
        other => panic!("a stale publish must conflict, got {other:?}"),
    }

    // A republish of the head that is already there is not a conflict and not a new history entry; it is how a mirror list
    // or a signature is corrected without pretending the content moved.
    let same = ManifestHead {
        previous: Some("b".repeat(64)),
        published_at: 2_300,
        ..second.clone()
    };
    let HeadOutcome::Published(written) = store
        .publish(experience, &same, &HostingFacts::default())
        .await
        .expect("publish")
    else {
        panic!("republishing the current head wins the swap");
    };
    assert_eq!(
        written.published_at, 2_100,
        "the head keeps the moment its hash first became the head"
    );

    let history: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM experience_manifest_history WHERE experience_id = $1",
    )
    .bind(experience)
    .fetch_one(&pool)
    .await
    .expect("history");
    assert_eq!(history, 2, "one row per hash the experience has held");

    let recorded: Vec<(String,)> = sqlx::query_as(
        "SELECT manifest_hash FROM experience_manifest_history WHERE experience_id = $1 ORDER BY published_at",
    )
    .bind(experience)
    .fetch_all(&pool)
    .await
    .expect("history rows");
    assert_eq!(
        recorded
            .iter()
            .map(|row| row.0.as_str())
            .collect::<Vec<_>>(),
        vec![first.manifest.as_str(), second.manifest.as_str()],
        "the previous head survives the move, which is what keeps its bytes retained"
    );
}

#[tokio::test]
async fn a_published_hash_survives_the_sweep_and_an_unreferenced_one_does_not() {
    let Some(pool) = database().await else {
        println!("SKIP publish_manifest: TEST_POSTGRES_URL is unset");
        return;
    };
    let experience = owned_experience(&pool).await;
    let store = Manifests::new(pool.clone());
    let published = head("a", None, 2_000);
    store
        .publish(experience, &published, &HostingFacts::default())
        .await
        .expect("publish");

    // Two objects at zero references whose reclaim window has passed: one the published head names, and one nothing
    // names. The sweep is global, so the assertion is about these two rows and not about its total.
    let control = "9".repeat(64);
    let now = 1_000_000_i64;
    for hash in [&published.document, &control] {
        sqlx::query(
            "INSERT INTO storage_object \
                 (experience_id, hash, bytes, refcount, committed_at, reclaim_after) \
             VALUES ($1, $2, $3, 0, $4, $5)",
        )
        .bind(experience)
        .bind(hash)
        .bind(1024_i64)
        .bind(now - 10)
        .bind(now - 1)
        .execute(&pool)
        .await
        .expect("storage object");
    }
    sqlx::query_scalar::<_, i64>("SELECT storage_sweep($1)")
        .bind(now)
        .fetch_one(&pool)
        .await
        .expect("sweep");

    let survivors: Vec<(String,)> =
        sqlx::query_as("SELECT hash FROM storage_object WHERE experience_id = $1")
            .bind(experience)
            .fetch_all(&pool)
            .await
            .expect("survivors");
    let hashes: Vec<&str> = survivors.iter().map(|row| row.0.as_str()).collect();
    assert_eq!(
        hashes,
        vec![published.document.as_str()],
        "the published document's bytes stay while a manifest history names them, and the unreferenced object goes"
    );
}

#[tokio::test]
async fn a_history_row_cannot_be_rewritten_and_the_bounds_are_the_database_s() {
    let Some(pool) = database().await else {
        println!("SKIP publish_manifest: TEST_POSTGRES_URL is unset");
        return;
    };
    let experience = owned_experience(&pool).await;
    let store = Manifests::new(pool.clone());
    let first = head("a", None, 2_000);
    store
        .publish(experience, &first, &HostingFacts::default())
        .await
        .expect("publish");

    let rewritten = sqlx::query("UPDATE experience_manifest_history SET manifest_hash = $1")
        .bind("b".repeat(64))
        .execute(&pool)
        .await;
    assert!(
        rewritten.is_err(),
        "the history is append-only: rewriting it would break the retention argument"
    );

    // The route checks these shapes too; the table is the second refusal, so a future caller that skips the route still
    // cannot record a manifest nobody can fetch or a signature that is not a whole one. Each attempt needs its own
    // experience: a primary-key conflict would be answered by `DO NOTHING` before the CHECK ever ran.
    let short_experience = owned_experience(&pool).await;
    let short = sqlx::query(
        "INSERT INTO experience_manifest \
             (experience_id, manifest_hash, document_hash, previous_hash, mirrors, signer, signature, published_at) \
         VALUES ($1, $2, $3, NULL, $4, $5, $6, $7) \
         ON CONFLICT (experience_id) DO NOTHING",
    )
    .bind(short_experience)
    .bind("c".repeat(64))
    .bind("d".repeat(64))
    .bind(vec!["https://mirror.example".to_owned()])
    .bind("e".repeat(64))
    .bind("f".repeat(127))
    .bind(2_000_i64)
    .execute(&pool)
    .await;
    assert!(short.is_err(), "a signature must be 128 hex, not 127");

    let unmirrored_experience = owned_experience(&pool).await;
    let unmirrored = sqlx::query(
        "INSERT INTO experience_manifest \
             (experience_id, manifest_hash, document_hash, previous_hash, mirrors, signer, signature, published_at) \
         VALUES ($1, $2, $3, NULL, $4, $5, $6, $7) \
         ON CONFLICT (experience_id) DO NOTHING",
    )
    .bind(unmirrored_experience)
    .bind("c".repeat(64))
    .bind("d".repeat(64))
    .bind(Vec::<String>::new())
    .bind("e".repeat(64))
    .bind("f".repeat(128))
    .bind(2_000_i64)
    .execute(&pool)
    .await;
    assert!(
        unmirrored.is_err(),
        "a manifest with no mirror is not fetchable"
    );
}
