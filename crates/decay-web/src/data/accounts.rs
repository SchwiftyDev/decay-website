//! Accounts: creation, lookup, and the ten one-time recovery codes (A0, A1).
//!
//! One transaction creates the account, its credential and its recovery codes,
//! so a half-made account cannot exist to be signed into. The password and the
//! codes arrive already hashed: hashing lives in [`crate::crypto`] and policy in
//! [`crate::auth::password`], and a store that hashed again would be a second
//! policy nobody validates.
//!
//! @requirements F-04, F-05, F-07

use std::fmt;

use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::{Error, Result};

/// Characters the codes are drawn from: Crockford base32, so a code can be read
/// aloud without `I`/`l` and `O`/`0` being confused.
const CODE_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Characters in a recovery code's secret half: 10 × 5 bits = 50 bits.
pub const CODE_SECRET_CHARS: usize = 10;

/// How many codes a new account receives.
pub const RECOVERY_CODE_COUNT: usize = 10;

/// What an account may be.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountRole {
    /// An ordinary player.
    Player,
    /// A player who may publish.
    Creator,
    /// Moderation. Always paired with a second factor at sign-in.
    Staff,
}

impl AccountRole {
    /// The value stored in the `role` column.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Creator => "creator",
            Self::Staff => "staff",
        }
    }

    /// Parse a stored value.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "player" => Some(Self::Player),
            "creator" => Some(Self::Creator),
            "staff" => Some(Self::Staff),
            _ => None,
        }
    }
}

/// Why a handle is refused. The message is shown to the person typing it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandleProblem {
    /// Shorter than three characters.
    TooShort,
    /// Longer than 32 characters.
    TooLong,
    /// A character outside `a-z`, `0-9`, `-` and `_`.
    BadCharacter,
    /// The first character is not a letter or a digit.
    BadStart,
}

impl fmt::Display for HandleProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::TooShort => "a handle needs at least 3 characters",
            Self::TooLong => "a handle is at most 32 characters",
            Self::BadCharacter => "a handle uses lower-case letters, digits, - and _",
            Self::BadStart => "a handle starts with a letter or a digit",
        };
        formatter.write_str(text)
    }
}

/// Check a handle against the rule the `account.handle` CHECK also enforces.
pub fn check_handle(handle: &str) -> std::result::Result<(), HandleProblem> {
    let length = handle.chars().count();
    if length < 3 {
        return Err(HandleProblem::TooShort);
    }
    if length > 32 {
        return Err(HandleProblem::TooLong);
    }
    let first = handle.chars().next().ok_or(HandleProblem::TooShort)?;
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return Err(HandleProblem::BadStart);
    }
    for character in handle.chars() {
        let allowed = character.is_ascii_lowercase()
            || character.is_ascii_digit()
            || character == '-'
            || character == '_';
        if !allowed {
            return Err(HandleProblem::BadCharacter);
        }
    }
    Ok(())
}

/// A freshly generated code: the public prefix and the secret half.
#[derive(Clone, Eq, PartialEq)]
pub struct RecoveryCode {
    /// The prefix the user types first; it is not secret.
    pub id: String,
    /// The secret half. Shown once, never stored in the clear.
    pub secret: String,
}

impl fmt::Debug for RecoveryCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A code in a log line is a credential in a log line.
        formatter
            .debug_struct("RecoveryCode")
            .field("id", &self.id)
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl RecoveryCode {
    /// The text a person copies, `id-secret`.
    #[must_use]
    pub fn display(&self) -> String {
        format!("{}-{}", self.id, self.secret)
    }
}

/// Ten codes with 50 bits of entropy each, from the OS entropy source.
pub fn generate_recovery_codes() -> Result<Vec<RecoveryCode>> {
    let mut codes = Vec::with_capacity(RECOVERY_CODE_COUNT);
    for _ in 0..RECOVERY_CODE_COUNT {
        let mut id_bytes = [0_u8; 4];
        let mut secret_bytes = [0_u8; 7];
        getrandom::getrandom(&mut id_bytes)
            .map_err(|error| Error::Config(format!("no OS entropy: {error}")))?;
        getrandom::getrandom(&mut secret_bytes)
            .map_err(|error| Error::Config(format!("no OS entropy: {error}")))?;
        codes.push(RecoveryCode {
            id: format!("{:08x}", u32::from_be_bytes(id_bytes)),
            secret: encode_50_bits(secret_bytes),
        });
    }
    Ok(codes)
}

// 7 bytes = 56 bits; the low 50 are used, five bits per character.
fn encode_50_bits(bytes: [u8; 7]) -> String {
    let mut value = 0_u64;
    for byte in bytes {
        value = (value << 8) | u64::from(byte);
    }
    let mut text = String::with_capacity(CODE_SECRET_CHARS);
    for index in (0..CODE_SECRET_CHARS).rev() {
        let slot = (value >> (index * 5)) & 0x1f;
        let character = CODE_ALPHABET[usize::try_from(slot).unwrap_or(0)];
        text.push(char::from(character));
    }
    text
}

/// One recovery code as it is stored: the id and the hash of the secret.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryCodeHash {
    /// The public prefix.
    pub id: String,
    /// An argon2id string from [`crate::crypto::hash_password`].
    pub argon2id: String,
}

/// A row as read back.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountRow {
    /// Stable account identity.
    pub id: Uuid,
    /// The value a session row is bound to.
    pub pseudonym: String,
    /// The creator-visible name.
    pub handle: Option<String>,
    /// Role.
    pub role: AccountRole,
    /// Live, suspended or deleted.
    pub state: String,
}

/// What a create needs.
#[derive(Clone, Debug)]
pub struct NewAccount {
    /// Mixed-radix public pseudonym.
    pub pseudonym: String,
    /// The requested handle.
    pub handle: String,
    /// Role.
    pub role: AccountRole,
    /// An argon2id string.
    pub password_hash: String,
    /// Exactly [`RECOVERY_CODE_COUNT`] hashed codes.
    pub recovery: Vec<RecoveryCodeHash>,
    /// Creation time.
    pub created_at: i64,
}

/// The answer a create gives.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreateOutcome {
    /// The account, credential and codes are committed.
    Created(Uuid),
    /// The handle is held by a live account.
    HandleTaken,
}

/// The accounts table and the codes beside it.
#[derive(Clone, Debug)]
pub struct Accounts {
    pool: PgPool,
}

impl Accounts {
    /// Bind the store.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Create an account with its credential and codes in one transaction.
    ///
    /// A duplicate handle surfaces as [`CreateOutcome::HandleTaken`] rather than a
    /// database error, because it is an answer the signup form shows.
    pub async fn create(&self, new: &NewAccount) -> Result<CreateOutcome> {
        check_handle(&new.handle).map_err(|problem| Error::Parse(problem.to_string()))?;
        if new.recovery.len() != RECOVERY_CODE_COUNT {
            return Err(Error::Parse(format!(
                "an account receives exactly {RECOVERY_CODE_COUNT} recovery codes"
            )));
        }
        if !new.password_hash.starts_with("$argon2id$") {
            return Err(Error::Parse(
                "the credential must arrive as an argon2id string".to_owned(),
            ));
        }

        let id = Uuid::new_v4();
        let mut transaction = self.pool.begin().await?;

        let inserted = sqlx::query(
            "INSERT INTO account (id, pseudonym, handle, role, state, created_at) \
             VALUES ($1, $2, $3, $4, 'active', $5)",
        )
        .bind(id)
        .bind(&new.pseudonym)
        .bind(&new.handle)
        .bind(new.role.as_str())
        .bind(new.created_at)
        .execute(&mut *transaction)
        .await;

        match inserted {
            Ok(_) => {}
            Err(error) if is_unique_violation(&error) => return Ok(CreateOutcome::HandleTaken),
            Err(error) => return Err(error.into()),
        }

        sqlx::query(
            "INSERT INTO account_credential (account_id, argon2id, updated_at) \
             VALUES ($1, $2, $3)",
        )
        .bind(id)
        .bind(&new.password_hash)
        .bind(new.created_at)
        .execute(&mut *transaction)
        .await?;

        for code in &new.recovery {
            sqlx::query(
                "INSERT INTO recovery_code (account_id, code_id, argon2id, created_at) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(id)
            .bind(&code.id)
            .bind(&code.argon2id)
            .bind(new.created_at)
            .execute(&mut *transaction)
            .await?;
        }

        transaction.commit().await?;
        Ok(CreateOutcome::Created(id))
    }

    /// Find the live account an external identity belongs to.
    pub async fn find_by_identity(
        &self,
        provider: &str,
        subject: &str,
    ) -> Result<Option<AccountRow>> {
        let row = sqlx::query(
            "SELECT a.id, a.pseudonym, a.handle, a.role, a.state \
             FROM account a JOIN account_identity i ON i.account_id = a.id \
             WHERE i.provider = $1 AND i.subject = $2 AND a.state <> 'deleted'",
        )
        .bind(provider)
        .bind(subject)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| row_to_account(&row)).transpose()
    }

    /// Create an account with no password, bound to one external identity.
    pub async fn create_identity_account(
        &self,
        pseudonym: &str,
        provider: &str,
        subject: &str,
        now_unix: i64,
    ) -> Result<Uuid> {
        let id = Uuid::new_v4();
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO account (id, pseudonym, handle, role, state, created_at) \
             VALUES ($1, $2, NULL, 'player', 'active', $3)",
        )
        .bind(id)
        .bind(pseudonym)
        .bind(now_unix)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO account_identity (provider, subject, account_id, created_at) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(provider)
        .bind(subject)
        .bind(id)
        .bind(now_unix)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(id)
    }

    /// Find a live account by handle. A deleted account's handle is released.
    pub async fn find_by_handle(&self, handle: &str) -> Result<Option<AccountRow>> {
        let row = sqlx::query(
            "SELECT id, pseudonym, handle, role, state \
             FROM account WHERE handle = $1 AND state <> 'deleted'",
        )
        .bind(handle)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| row_to_account(&row)).transpose()
    }

    /// Find a live account by its public pseudonym, which a session carries.
    pub async fn find_by_pseudonym(&self, pseudonym: &str) -> Result<Option<AccountRow>> {
        let row = sqlx::query(
            "SELECT id, pseudonym, handle, role, state \
             FROM account WHERE pseudonym = $1 AND state <> 'deleted'",
        )
        .bind(pseudonym)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| row_to_account(&row)).transpose()
    }

    /// Find any account by id.
    pub async fn find_by_id(&self, id: Uuid) -> Result<Option<AccountRow>> {
        let row = sqlx::query(
            "SELECT id, pseudonym, handle, role, state \
             FROM account WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| row_to_account(&row)).transpose()
    }

    /// Replace the stored credential. False when the account has no credential row.
    pub async fn update_credential(&self, id: Uuid, argon2id: &str, now_unix: i64) -> Result<bool> {
        let result = sqlx::query(
            "UPDATE account_credential SET argon2id = $2, updated_at = $3 WHERE account_id = $1",
        )
        .bind(id)
        .bind(argon2id)
        .bind(now_unix)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// The stored argon2id string for an account, for verification.
    pub async fn credential(&self, id: Uuid) -> Result<Option<String>> {
        let row = sqlx::query("SELECT argon2id FROM account_credential WHERE account_id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.map(|row| row.try_get("argon2id"))
            .transpose()
            .map_err(Into::into)
    }

    /// The hash behind one unused code id.
    pub async fn recovery_code(&self, id: Uuid, code_id: &str) -> Result<Option<String>> {
        let row = sqlx::query(
            "SELECT argon2id FROM recovery_code \
             WHERE account_id = $1 AND code_id = $2 AND used_at IS NULL",
        )
        .bind(id)
        .bind(code_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| row.try_get("argon2id"))
            .transpose()
            .map_err(Into::into)
    }

    /// Spend a code. False means it was already used, which revokes nothing.
    pub async fn use_recovery_code(&self, id: Uuid, code_id: &str, now_unix: i64) -> Result<bool> {
        let result = sqlx::query(
            "UPDATE recovery_code SET used_at = $3 \
             WHERE account_id = $1 AND code_id = $2 AND used_at IS NULL",
        )
        .bind(id)
        .bind(code_id)
        .bind(now_unix)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// Mark an account deleted and release its handle, keeping the id.
    pub async fn delete(&self, id: Uuid, now_unix: i64) -> Result<bool> {
        let result = sqlx::query(
            "UPDATE account SET state = 'deleted', deleted_at = $2, handle = NULL \
             WHERE id = $1 AND state <> 'deleted'",
        )
        .bind(id)
        .bind(now_unix)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }
}

fn row_to_account(row: &sqlx::postgres::PgRow) -> Result<AccountRow> {
    let role_text: String = row.try_get("role")?;
    let role = AccountRole::parse(&role_text)
        .ok_or_else(|| Error::Parse(format!("stored role {role_text:?} is unknown")))?;
    Ok(AccountRow {
        id: row.try_get("id")?,
        pseudonym: row.try_get("pseudonym")?,
        handle: row.try_get("handle")?,
        role,
        state: row.try_get("state")?,
    })
}

fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(sqlx::error::DatabaseError::is_unique_violation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f04_handles_follow_the_column_rule() {
        assert!(check_handle("moon").is_ok());
        assert!(check_handle("a-b_c9").is_ok());
        assert_eq!(check_handle("ab"), Err(HandleProblem::TooShort));
        assert_eq!(check_handle(&"a".repeat(33)), Err(HandleProblem::TooLong));
        assert_eq!(check_handle("-moon"), Err(HandleProblem::BadStart));
        assert_eq!(check_handle("moon boy"), Err(HandleProblem::BadCharacter));
        assert_eq!(check_handle("Moon"), Err(HandleProblem::BadStart));
    }

    #[test]
    fn f07_codes_are_ten_chars_from_the_closed_alphabet() {
        let codes = generate_recovery_codes().unwrap();
        assert_eq!(codes.len(), RECOVERY_CODE_COUNT);
        for code in &codes {
            assert_eq!(code.secret.chars().count(), CODE_SECRET_CHARS);
            assert_eq!(code.id.chars().count(), 8);
            assert!(
                code.secret
                    .chars()
                    .all(|character| "0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(character))
            );
        }
    }

    #[test]
    fn f07_codes_do_not_repeat() {
        let codes = generate_recovery_codes().unwrap();
        let mut seen: Vec<&str> = codes.iter().map(|code| code.secret.as_str()).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), RECOVERY_CODE_COUNT);
    }

    #[test]
    fn f07_a_code_prints_with_its_id_and_never_its_secret_in_debug() {
        let code = RecoveryCode {
            id: "0a1b2c3d".to_owned(),
            secret: "ABCDEFGHJK".to_owned(),
        };
        assert_eq!(code.display(), "0a1b2c3d-ABCDEFGHJK");
        let debug = format!("{code:?}");
        assert!(!debug.contains("ABCDEFGHJK"));
        assert!(debug.contains("0a1b2c3d"));
    }

    #[test]
    fn f07_fifty_bits_are_encoded_high_to_low() {
        let zero = encode_50_bits([0; 7]);
        assert_eq!(zero, "0000000000");
        let mut bytes = [0_u8; 7];
        bytes[6] = 8; // the last character takes bits 0..5, so 8 is alphabet slot 8
        let text = encode_50_bits(bytes);
        assert_eq!(text.chars().last(), Some('8'));
    }
}
