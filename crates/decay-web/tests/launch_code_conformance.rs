#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::unwrap_used
)]
//! The launch-code contract, run against both stores.
//!
//! `R-CONFORMANCE`: one behaviour, two implementations, one suite. The memory store runs always. The
//! Postgres arm runs when `TEST_POSTGRES_URL` names the fixture database; with `TEST_REQUIRE_POSTGRES=1`
//! and no DSN it fails instead of passing by absence, so a release lane cannot mistake a skip for a test.
//!
//! The contract is deliberately narrow: what a launcher can observe. Ownership is checked before the
//! clock (a stranger must not learn that a code exists or has expired), the clock is checked before the
//! spent flag (past its minute a code is expired even if it was redeemed), a retry by the owner returns
//! the same intent, and a foreign origin or account burns nothing.
//!
//! The ticket quota's two inputs are part of that contract, because a count the two stores disagree about
//! is a launch refused on one deployment and served on another: `live_for` counts unspent, unexpired codes
//! for one account (the mint cap), and `revoke` drops a replaced code (the resume path).

use decay_web::ids::{GameId, Pseudonym};
use decay_web::play::{
    Consume, LaunchCode, LaunchCodeStore, LaunchIntent, LaunchTicket, MemoryLaunchCodeStore,
    Origin, PgLaunchCodeStore, Take,
};
use uuid::Uuid;

fn site() -> Origin {
    Origin::parse("https://decay.example").expect("origin")
}

// Long enough for the `account.pseudonym` check the fixture database enforces (16..64), short enough
// to stay readable in a failure.
const OWNER: &str = "conformance-owner-0001";
const STRANGER: &str = "conformance-stranger-01";

fn account(name: &str) -> Pseudonym {
    Pseudonym::parse(name).expect("account")
}

fn ticket(game: GameId, owner: &Pseudonym, expires_at: i64) -> LaunchTicket {
    LaunchTicket {
        code: LaunchCode::generate().expect("code"),
        game,
        account: owner.clone(),
        jti: Uuid::new_v4(),
        attempt: "conformance".to_owned(),
        expires_at,
    }
}

fn consumed(result: Consume) -> LaunchIntent {
    match result {
        Consume::Consumed(intent) => intent,
        other => panic!("expected Consumed, got {other:?}"),
    }
}

async fn contract<S: LaunchCodeStore>(store: &S) {
    let here = site();
    let foreign = Origin::parse("https://evil.example").expect("origin");
    let owner = account(OWNER);
    let stranger = account(STRANGER);
    let game = GameId::new(Uuid::new_v4());

    // A code nobody issued is unknown: not expired, not a mismatch.
    assert!(matches!(
        store
            .consume(&LaunchCode::generate().unwrap(), &here, &owner, 10)
            .await
            .unwrap(),
        Consume::Unknown
    ));

    // The count the mint quota reads, taken before the first issue so the assertion survives a fixture
    // database that still holds rows from an earlier run.
    let live_before = store.live_for(&owner, 901).await.unwrap();
    let stranger_live = store.live_for(&stranger, 901).await.unwrap();

    let first = ticket(game, &owner, 1_000);
    store.issue(&first, &here).await.unwrap();
    assert_eq!(
        store.live_for(&owner, 901).await.unwrap(),
        live_before + 1,
        "an issued code is one live ticket"
    );
    assert_eq!(
        store.live_for(&stranger, 901).await.unwrap(),
        stranger_live,
        "and it belongs to one account"
    );

    // Neither a foreign origin nor another account burns it.
    assert!(matches!(
        store
            .consume(&first.code, &foreign, &owner, 900)
            .await
            .unwrap(),
        Consume::Mismatch
    ));
    assert!(matches!(
        store
            .consume(&first.code, &here, &stranger, 900)
            .await
            .unwrap(),
        Consume::Mismatch
    ));

    let intent = consumed(
        store
            .consume(&first.code, &here, &owner, 900)
            .await
            .unwrap(),
    );
    assert_eq!(intent.game, game);
    assert_eq!(intent.account, owner);
    assert_eq!(intent.jti, first.jti);
    assert_eq!(
        store.live_for(&owner, 901).await.unwrap(),
        live_before,
        "a spent code stops counting inside its minute, which is what lets a player launch again"
    );

    // A retry by the owner is the same launch, not a second one.
    let retry = consumed(
        store
            .consume(&first.code, &here, &owner, 901)
            .await
            .unwrap(),
    );
    assert_eq!(retry.jti, first.jti);

    // The minute is absolute: past it, even a spent code reads expired.
    assert!(matches!(
        store
            .consume(&first.code, &here, &owner, 1_000)
            .await
            .unwrap(),
        Consume::Expired
    ));

    // `take` follows the same ownership rule and the same clock.
    let second = ticket(game, &owner, 2_000);
    store.issue(&second, &here).await.unwrap();
    let live_at_1900 = store.live_for(&owner, 1_900).await.unwrap();
    assert_eq!(live_at_1900, live_before + 1, "an unspent code counts.");
    assert_eq!(
        store.live_for(&owner, 2_000).await.unwrap(),
        live_before,
        "the expiry second is already past the minute"
    );
    assert!(matches!(
        store.take(&second.code, &foreign, 1_900).await.unwrap(),
        Take::Mismatch
    ));
    let taken = match store.take(&second.code, &here, 1_900).await.unwrap() {
        Take::Taken(intent) => intent,
        other => panic!("expected Taken, got {other:?}"),
    };
    assert_eq!(taken.jti, second.jti);
    assert!(matches!(
        store.take(&second.code, &here, 1_950).await.unwrap(),
        Take::Taken(_)
    ));
    assert!(matches!(
        store.take(&second.code, &here, 2_000).await.unwrap(),
        Take::Expired
    ));

    // Revocation is the resume path: the code a page stopped showing must stop counting and stop admitting.
    let replaced = ticket(game, &owner, 3_000);
    store.issue(&replaced, &here).await.unwrap();
    let live = store.live_for(&owner, 2_500).await.unwrap();
    store.revoke(&replaced.code.hash()).await.unwrap();
    assert_eq!(
        store.live_for(&owner, 2_500).await.unwrap(),
        live - 1,
        "a revoked code is not live"
    );
    assert!(
        matches!(
            store
                .consume(&replaced.code, &here, &owner, 2_501)
                .await
                .unwrap(),
            Consume::Unknown
        ),
        "a revoked code is unknown, not expired: nothing about it is left to tell"
    );
}

#[tokio::test]
async fn memory_store_obeys_the_contract() {
    contract(&MemoryLaunchCodeStore::new()).await;
}

#[tokio::test]
async fn postgres_store_obeys_the_contract() {
    let dsn = std::env::var("TEST_POSTGRES_URL").ok();
    let dsn = dsn.filter(|value| !value.trim().is_empty());
    let required = std::env::var("TEST_REQUIRE_POSTGRES")
        .map(|value| value == "1")
        .unwrap_or(false);
    let Some(dsn) = dsn else {
        assert!(
            !required,
            "TEST_REQUIRE_POSTGRES=1 but TEST_POSTGRES_URL is unset: BLOCKED, not passed"
        );
        eprintln!("BLOCKED postgres_store_obeys_the_contract: TEST_POSTGRES_URL is unset");
        return;
    };

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&dsn)
        .await
        .expect("connect to TEST_POSTGRES_URL");
    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .expect("apply migrations");
    // `launch_code` references `account (pseudonym)`, so the fixture owns its two actors rather than
    // borrowing a seeded account that another suite may delete.
    for pseudonym in [OWNER, STRANGER] {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO account (id, pseudonym, handle, role, state, created_at, account_key) \
             VALUES ($1, $2, NULL, 'player', 'active', 0, $3) \
             ON CONFLICT (pseudonym) DO NOTHING",
        )
        .bind(id)
        .bind(pseudonym)
        .bind(decay_web::data::accounts::account_key(id))
        .execute(&pool)
        .await
        .expect("create the fixture account");
    }
    contract(&PgLaunchCodeStore::new(pool)).await;
}
