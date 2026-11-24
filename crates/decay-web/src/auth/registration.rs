//! Signup and sign-in over the accounts store (A1b).
//!
//! The store commits; this module decides. It runs the password policy and the
//! breach seam before hashing, hashes the ten recovery codes so the plain codes
//! exist only in the reply, and turns a refusal into a sentence a form can show
//! rather than an error page.
//!
//! Sign-in verifies the password through [`crate::crypto::verify_password`] and
//! issues the session through [`SessionManager`], which is the only place a
//! session row is written. An unknown handle pays the same hashing cost as a
//! wrong password, so the response time does not answer "does this account
//! exist".
//!
//! @requirements F-04, F-05, F-07, F-12

use crate::crypto::{hash_password, verify_password};
use crate::data::accounts::{
    AccountRole, AccountRow, Accounts, CreateOutcome, NewAccount, RECOVERY_CODE_COUNT,
    RecoveryCode, RecoveryCodeHash, check_handle, generate_recovery_codes,
};
use crate::error::Result;
use crate::ids::Pseudonym;

use super::password::{BreachChecker, BreachStatus, PasswordPolicy};
use super::session::{AuthLevel, AuthMethod, IssuedSession, SessionManager};

/// What a signup form posts.
#[derive(Clone, Debug)]
pub struct SignupRequest {
    /// The requested handle.
    pub handle: String,
    /// The chosen password, never logged.
    pub password: String,
    /// The account's public pseudonym, minted by the caller.
    pub pseudonym: String,
}

/// The answer a signup gives.
// Returned once per signup. Boxing the account would make every caller unwrap a box for a value that lives until the
// request ends.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Eq, PartialEq)]
pub enum SignupOutcome {
    /// Created. `codes` is the only copy that will ever exist in the clear.
    Created {
        /// The committed account.
        account: AccountRow,
        /// Ten one-time codes, to show once.
        codes: Vec<RecoveryCode>,
    },
    /// The handle belongs to a live account.
    HandleTaken,
    /// User input refused, with the sentence the form shows.
    Refused(String),
}

/// The answer a sign-in gives.
// Returned once per sign-in; boxing the account would make every caller unwrap a box for a value that lives until the
// request ends.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum SignInOutcome {
    /// The password matched and a session was written.
    SignedIn {
        /// The account that signed in.
        account: AccountRow,
        /// The issued token and its record.
        issued: IssuedSession,
    },
    /// Handle, password or account state did not match. One answer for all three.
    Refused,
}

impl std::fmt::Debug for SignupOutcome {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Created { account, codes } => formatter
                .debug_struct("Created")
                .field("account", &account.id)
                .field("codes", &codes.len())
                .finish(),
            Self::HandleTaken => formatter.write_str("HandleTaken"),
            Self::Refused(reason) => formatter.debug_tuple("Refused").field(reason).finish(),
        }
    }
}

/// Validate a signup and assemble the row a store will commit.
pub fn prepare(
    handle: &str,
    role: AccountRole,
    pseudonym: &str,
    password_hash: &str,
    recovery: Vec<RecoveryCodeHash>,
    now_unix: i64,
) -> Result<NewAccount> {
    check_handle(handle).map_err(|problem| crate::error::Error::Parse(problem.to_string()))?;
    if recovery.len() != RECOVERY_CODE_COUNT {
        return Err(crate::error::Error::Parse(format!(
            "an account receives exactly {RECOVERY_CODE_COUNT} recovery codes"
        )));
    }
    if !password_hash.starts_with("$argon2id$") {
        return Err(crate::error::Error::Parse(
            "the credential must arrive as an argon2id string".to_owned(),
        ));
    }
    Ok(NewAccount {
        pseudonym: pseudonym.to_owned(),
        handle: handle.to_owned(),
        role,
        password_hash: password_hash.to_owned(),
        recovery,
        created_at: now_unix,
    })
}

/// Hash the secret half of each code. The plain codes leave this function only
/// in the caller's reply, so a database read cannot produce a working code.
pub fn hash_recovery_codes(codes: &[RecoveryCode]) -> Result<Vec<RecoveryCodeHash>> {
    let mut hashed = Vec::with_capacity(codes.len());
    for code in codes {
        hashed.push(RecoveryCodeHash {
            id: code.id.clone(),
            argon2id: hash_password(&code.secret)?,
        });
    }
    Ok(hashed)
}

/// Validate, hash, generate codes and commit. The account is a player; becoming
/// a creator is a separate, reviewed transition.
pub async fn signup<C: BreachChecker>(
    accounts: &Accounts,
    policy: &PasswordPolicy,
    checker: &C,
    request: &SignupRequest,
    now_unix: i64,
) -> Result<SignupOutcome> {
    if let Err(problem) = check_handle(&request.handle) {
        return Ok(SignupOutcome::Refused(problem.to_string()));
    }
    if let Err(error) = policy.validate(&request.password) {
        return Ok(SignupOutcome::Refused(error.to_string()));
    }
    match checker.check(&request.password).await {
        BreachStatus::Safe => {}
        BreachStatus::Breached => {
            return Ok(SignupOutcome::Refused(
                "that password appears in a breach corpus; choose another".to_owned(),
            ));
        }
        // No answer is not a pass: an unchecked password is the thing the seam exists to prevent.
        BreachStatus::Unavailable => {
            return Ok(SignupOutcome::Refused(
                "password checking is unavailable right now; try again shortly".to_owned(),
            ));
        }
    }

    let password_hash = hash_password(&request.password)?;
    let codes = generate_recovery_codes()?;
    let hashed = hash_recovery_codes(&codes)?;
    let new = prepare(
        &request.handle,
        AccountRole::Player,
        &request.pseudonym,
        &password_hash,
        hashed,
        now_unix,
    )?;

    match accounts.create(&new).await? {
        CreateOutcome::Created(id) => {
            let account = accounts.find_by_id(id).await?.ok_or_else(|| {
                crate::error::Error::Config(
                    "the account vanished inside its own transaction".to_owned(),
                )
            })?;
            Ok(SignupOutcome::Created { account, codes })
        }
        CreateOutcome::HandleTaken => Ok(SignupOutcome::HandleTaken),
    }
}

/// Verify a handle and password, then issue a session.
pub async fn sign_in(
    accounts: &Accounts,
    sessions: &SessionManager,
    handle: &str,
    password: &str,
    ttl_secs: i64,
) -> Result<SignInOutcome> {
    let Some(account) = accounts.find_by_handle(handle).await? else {
        // An unknown handle pays the same hashing cost as a wrong password, so
        // the timing does not tell a stranger whether the account exists.
        let _unused = hash_password(password)?;
        return Ok(SignInOutcome::Refused);
    };
    let Some(encoded) = accounts.credential(account.id).await? else {
        return Ok(SignInOutcome::Refused);
    };
    if !verify_password(password, &encoded) {
        return Ok(SignInOutcome::Refused);
    }
    let subject = Pseudonym::parse(&account.pseudonym)?;
    let issued = sessions
        .create(
            subject,
            AuthLevel::Authenticated,
            vec![AuthMethod::Password],
            ttl_secs,
        )
        .await?;
    Ok(SignInOutcome::SignedIn { account, issued })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::accounts::RecoveryCodeHash;

    fn hashes(count: usize) -> Vec<RecoveryCodeHash> {
        (0..count)
            .map(|index| RecoveryCodeHash {
                id: format!("{index:08x}"),
                argon2id: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$ZmFrZWhhc2g".to_owned(),
            })
            .collect()
    }

    #[test]
    fn f04_prepare_refuses_an_unusable_handle() {
        let refused = prepare(
            "AB",
            AccountRole::Player,
            "pseudonym-pseudonym",
            "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$ZmFrZWhhc2g",
            hashes(RECOVERY_CODE_COUNT),
            1_000,
        );
        assert!(refused.is_err());
    }

    #[test]
    fn f07_prepare_needs_exactly_ten_codes_and_an_argon2id_credential() {
        let short = prepare(
            "moon",
            AccountRole::Player,
            "pseudonym-pseudonym",
            "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$ZmFrZWhhc2g",
            hashes(RECOVERY_CODE_COUNT - 1),
            1_000,
        );
        assert!(short.is_err());

        let plain = prepare(
            "moon",
            AccountRole::Player,
            "pseudonym-pseudonym",
            "hunter2",
            hashes(RECOVERY_CODE_COUNT),
            1_000,
        );
        assert!(plain.is_err());

        let ok = prepare(
            "moon",
            AccountRole::Player,
            "pseudonym-pseudonym",
            "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$ZmFrZWhhc2g",
            hashes(RECOVERY_CODE_COUNT),
            1_000,
        )
        .unwrap();
        assert_eq!(ok.role, AccountRole::Player);
        assert_eq!(ok.created_at, 1_000);
        assert_eq!(ok.recovery.len(), RECOVERY_CODE_COUNT);
    }

    #[test]
    fn f07_recovery_codes_are_hashed_not_stored() {
        let codes = generate_recovery_codes().unwrap();
        let hashed = hash_recovery_codes(&codes).unwrap();
        assert_eq!(hashed.len(), codes.len());
        for (plain, stored) in codes.iter().zip(hashed.iter()) {
            assert_eq!(plain.id, stored.id);
            assert!(stored.argon2id.starts_with("$argon2id$"));
            assert!(!stored.argon2id.contains(&plain.secret));
        }
    }
}
