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
    /// The platform account: not a person, cannot sign in, owns first-party content.
    System,
}

impl AccountRole {
    /// The value stored in the `role` column.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Creator => "creator",
            Self::Staff => "staff",
            Self::System => "system",
        }
    }

    /// Parse a stored value.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "player" => Some(Self::Player),
            "creator" => Some(Self::Creator),
            "staff" => Some(Self::Staff),
            "system" => Some(Self::System),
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
    /// The first character is not a lower-case letter or a digit.
    BadStart,
    /// The last character is an underscore.
    UnderscoreAtEnd,
    /// More than one underscore.
    TooManyUnderscores,
}

impl fmt::Display for HandleProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::TooShort => "a handle needs at least 3 characters",
            Self::TooLong => "a handle is at most 32 characters",
            Self::BadCharacter => "a handle uses lower-case letters, numbers and one underscore",
            Self::BadStart => "a handle starts with a lower-case letter or a number",
            Self::UnderscoreAtEnd => "a handle cannot end with an underscore",
            Self::TooManyUnderscores => "a handle can use one underscore",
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
    let mut underscores = 0;
    for character in handle.chars() {
        match character {
            'a'..='z' | '0'..='9' => {}
            '_' => underscores += 1,
            _ => return Err(HandleProblem::BadCharacter),
        }
    }
    if underscores > 1 {
        return Err(HandleProblem::TooManyUnderscores);
    }
    if handle.ends_with('_') {
        return Err(HandleProblem::UnderscoreAtEnd);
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
    /// The number in the profile URL, assigned in creation order.
    pub user_number: i64,
    /// The value a session row is bound to.
    pub pseudonym: String,
    /// The creator-visible name, and the one unique public handle.
    pub handle: Option<String>,
    /// The name shown on the profile, chosen by the person. May differ from the handle.
    pub display_name: Option<String>,
    /// `YYYY-MM-DD`. Never shown on a profile; it exists to answer an age question.
    pub date_of_birth: Option<String>,
    /// Role.
    pub role: AccountRole,
    /// Live, suspended or deleted.
    pub state: String,
}

impl AccountRow {
    /// Whether the person has finished the step Discord cannot do for them. A session can exist without this being
    /// true, and the site sends such a session back to `/welcome` rather than letting it browse.
    #[must_use]
    pub fn profile_complete(&self) -> bool {
        self.handle.is_some() && self.display_name.is_some() && self.date_of_birth.is_some()
    }

    /// The profile's display name: the chosen display name, otherwise the handle. The chrome uses [`Self::chrome_label`]
    /// instead, because the editor and player name the account by its public handle.
    #[must_use]
    pub fn preferred_name(&self) -> Option<&str> {
        self.display_name.as_deref().or(self.handle.as_deref())
    }

    /// The one name the chrome shows: `@handle` when the account has one, otherwise its display name. This is the same
    /// order the editor and player use, so a handle change is visible everywhere without the surfaces disagreeing about
    /// which name identifies the account.
    #[must_use]
    pub fn chrome_label(&self) -> Option<String> {
        self.handle
            .as_deref()
            .map(|handle| format!("@{handle}"))
            .or_else(|| self.display_name.clone())
    }
}

/// Which part of the profile a refusal is about, so the form can mark that field and not all three.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileField {
    /// The unique public username.
    Handle,
    /// The name shown on the profile.
    DisplayName,
    /// The date of birth.
    DateOfBirth,
}

impl ProfileField {
    /// The `name` of the input this field is.
    #[must_use]
    pub const fn input_name(self) -> &'static str {
        match self {
            Self::Handle => "handle",
            Self::DisplayName => "display_name",
            Self::DateOfBirth => "date_of_birth",
        }
    }
}

/// The answer a profile completion gives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileOutcome {
    /// The account now has a handle, a display name and a date of birth.
    Completed,
    /// Another live account holds that handle.
    HandleTaken,
    /// A value was refused before the database saw it: which field, with a sentence for the form.
    Refused(ProfileField, &'static str),
}

/// Whether `text` is a real calendar date written `YYYY-MM-DD`. The column checks the shape; this checks that the
/// day exists, so 2026-02-30 is refused here rather than becoming a stored impossibility.
#[must_use]
pub fn check_date_of_birth(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        text[0..4].parse::<u32>(),
        text[5..7].parse::<u32>(),
        text[8..10].parse::<u32>(),
    ) else {
        return false;
    };
    if !(1900..=2100).contains(&year) || !(1..=12).contains(&month) {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=last).contains(&day)
}

/// Check a display name against the rule the column enforces, with a sentence for the form.
pub fn check_display_name(text: &str) -> std::result::Result<(), &'static str> {
    let trimmed = text.trim();
    let length = trimmed.chars().count();
    if length == 0 {
        return Err("a display name needs at least one character");
    }
    if length > 32 {
        return Err("a display name is at most 32 characters");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("a display name cannot contain control characters");
    }
    Ok(())
}

/// The private 60-bit key the engine addresses an account by: the first fifteen hex digits of its UUID, as a positive
/// `BIGINT`. It is not displayed and it is not the profile number; migration 0013 derives the same bits in SQL, and
/// the two must agree or a shard and the origin would be talking about different accounts.
#[must_use]
pub fn account_key(id: Uuid) -> i64 {
    i64::try_from(id.as_u128() >> 68).unwrap_or(0)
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
            "INSERT INTO account (id, pseudonym, handle, role, state, created_at, account_key) \
             VALUES ($1, $2, $3, $4, 'active', $5, $6)",
        )
        .bind(id)
        .bind(&new.pseudonym)
        .bind(&new.handle)
        .bind(new.role.as_str())
        .bind(new.created_at)
        .bind(account_key(id))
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
            "SELECT a.id, a.user_number, a.pseudonym, a.handle, a.display_name, a.date_of_birth, a.role, a.state \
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
            "INSERT INTO account (id, pseudonym, handle, role, state, created_at, account_key) \
             VALUES ($1, $2, NULL, 'player', 'active', $3, $4)",
        )
        .bind(id)
        .bind(pseudonym)
        .bind(now_unix)
        .bind(account_key(id))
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
            "SELECT id, user_number, pseudonym, handle, display_name, date_of_birth, role, state \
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
            "SELECT id, user_number, pseudonym, handle, display_name, date_of_birth, role, state \
             FROM account WHERE pseudonym = $1 AND state <> 'deleted'",
        )
        .bind(pseudonym)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| row_to_account(&row)).transpose()
    }

    /// Find several accounts at once, so a page of assets can name each owner without one query per row.
    pub async fn find_by_ids(&self, ids: &[Uuid]) -> Result<Vec<AccountRow>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query(
            "SELECT id, user_number, pseudonym, handle, display_name, date_of_birth, role, state \
             FROM account WHERE id = ANY($1)",
        )
        .bind(ids)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(row_to_account).collect()
    }

    /// Find any account by id.
    pub async fn find_by_id(&self, id: Uuid) -> Result<Option<AccountRow>> {
        let row = sqlx::query(
            "SELECT id, user_number, pseudonym, handle, display_name, date_of_birth, role, state \
             FROM account WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| row_to_account(&row)).transpose()
    }

    /// Find a live account by the number in its profile URL.
    pub async fn find_by_number(&self, number: i64) -> Result<Option<AccountRow>> {
        let row = sqlx::query(
            "SELECT id, user_number, pseudonym, handle, display_name, date_of_birth, role, state \
             FROM account WHERE user_number = $1 AND state <> 'deleted'",
        )
        .bind(number)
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

    /// Finish a Discord-created account: its handle, the name people see, and the date it was born.
    ///
    /// The update is one statement, so an account cannot end up with a handle and no display name. A handle another
    /// live account holds is reported as [`ProfileOutcome::HandleTaken`] rather than as a database error, because it
    /// is an answer the form has to show.
    pub async fn set_profile(
        &self,
        pseudonym: &str,
        handle: &str,
        display_name: &str,
        date_of_birth: &str,
    ) -> Result<ProfileOutcome> {
        // A username is stored lower-case, and `Decayu` and `decayu` are the same name to the person typing it. Folding
        // here means the mixed-case name a person naturally types is accepted instead of being refused by a rule they
        // cannot see, and the unique index still decides who holds the name.
        let handle = handle.trim().to_ascii_lowercase();
        if let Err(problem) = check_handle(&handle) {
            return Ok(ProfileOutcome::Refused(
                ProfileField::Handle,
                match problem {
                    HandleProblem::TooShort => "a username needs at least 3 characters",
                    HandleProblem::TooLong => "a username is at most 32 characters",
                    HandleProblem::BadCharacter => {
                        "a username uses lower-case letters, numbers and one underscore"
                    }
                    HandleProblem::BadStart => {
                        "a username starts with a lower-case letter or a number"
                    }
                    HandleProblem::UnderscoreAtEnd => "a username cannot end with an underscore",
                    HandleProblem::TooManyUnderscores => "a username can use one underscore",
                },
            ));
        }
        if let Err(problem) = check_display_name(display_name) {
            return Ok(ProfileOutcome::Refused(ProfileField::DisplayName, problem));
        }
        if !check_date_of_birth(date_of_birth) {
            return Ok(ProfileOutcome::Refused(
                ProfileField::DateOfBirth,
                "enter a real date of birth",
            ));
        }
        let result = sqlx::query(
            "UPDATE account SET handle = $2, display_name = $3, date_of_birth = $4 \
             WHERE pseudonym = $1 AND state = 'active'",
        )
        .bind(pseudonym)
        .bind(&handle)
        .bind(display_name.trim())
        .bind(date_of_birth)
        .execute(&self.pool)
        .await;
        match result {
            Ok(done) if done.rows_affected() == 1 => Ok(ProfileOutcome::Completed),
            Ok(_) => Ok(ProfileOutcome::Refused(
                ProfileField::Handle,
                "that account is not active",
            )),
            Err(error) if is_unique_violation(&error) => Ok(ProfileOutcome::HandleTaken),
            Err(error) => Err(error.into()),
        }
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

    /// Erase an account and everything the schema keeps for it.
    ///
    /// A hard delete rather than [`Self::delete`]'s tombstone: the request is that the data is gone, and every table
    /// that names an account does so through a foreign key with `ON DELETE CASCADE`, so the row is the single thing
    /// that has to go. The identity link goes with it, which is what lets the same provider subject sign in again and
    /// receive a new, empty account instead of the erased one.
    ///
    /// `web_session` is the exception: its `subject_pseudonym` is text, not a reference, so the cascade cannot reach
    /// it and a surviving row would be a live session for an account that no longer exists. The account row is locked
    /// first, so a write racing this erase either finishes before it (and is erased) or finds nothing to write to.
    ///
    /// The audit chain is append-only and has no foreign key here: erasing its rows would break every later hash, so
    /// the caller records the erasure instead. Those entries name a random pseudonym, which nothing can tie back to a
    /// provider subject once the identity row is gone.
    pub async fn erase(&self, id: Uuid, _now_unix: i64) -> Result<bool> {
        let mut transaction = self.pool.begin().await?;
        let pseudonym: Option<String> =
            sqlx::query_scalar("SELECT pseudonym FROM account WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *transaction)
                .await?;
        let Some(pseudonym) = pseudonym else {
            transaction.rollback().await?;
            return Ok(false);
        };
        sqlx::query("DELETE FROM web_session WHERE subject_pseudonym = $1")
            .bind(&pseudonym)
            .execute(&mut *transaction)
            .await?;
        let removed = sqlx::query("DELETE FROM account WHERE id = $1")
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(removed.rows_affected() == 1)
    }
}

fn row_to_account(row: &sqlx::postgres::PgRow) -> Result<AccountRow> {
    let role_text: String = row.try_get("role")?;
    let role = AccountRole::parse(&role_text)
        .ok_or_else(|| Error::Parse(format!("stored role {role_text:?} is unknown")))?;
    Ok(AccountRow {
        id: row.try_get("id")?,
        user_number: row.try_get("user_number")?,
        pseudonym: row.try_get("pseudonym")?,
        handle: row.try_get("handle")?,
        display_name: row.try_get("display_name")?,
        date_of_birth: row.try_get("date_of_birth")?,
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
    fn f04_the_chrome_uses_the_handle_and_the_profile_uses_the_display_name() {
        let account = AccountRow {
            id: Uuid::nil(),
            user_number: 7,
            pseudonym: "acct_000000000000000000000000".to_owned(),
            handle: Some("moon".to_owned()),
            display_name: Some("Moon".to_owned()),
            date_of_birth: Some("2000-01-01".to_owned()),
            role: AccountRole::Player,
            state: "live".to_owned(),
        };
        assert_eq!(account.chrome_label().as_deref(), Some("@moon"));
        assert_eq!(account.preferred_name(), Some("Moon"));

        let display_only = AccountRow {
            handle: None,
            ..account
        };
        assert_eq!(display_only.chrome_label().as_deref(), Some("Moon"));
        assert_eq!(display_only.preferred_name(), Some("Moon"));
    }

    #[test]
    fn f04_handles_follow_the_column_rule() {
        assert!(check_handle("moon").is_ok());
        assert!(check_handle("a_b9").is_ok());
        assert_eq!(check_handle("ab"), Err(HandleProblem::TooShort));
        assert_eq!(check_handle(&"a".repeat(33)), Err(HandleProblem::TooLong));
        assert_eq!(check_handle("moon-"), Err(HandleProblem::BadCharacter));
        assert_eq!(check_handle("a-b_c9"), Err(HandleProblem::BadCharacter));
        assert_eq!(check_handle("_moon"), Err(HandleProblem::BadStart));
        assert_eq!(check_handle("moon_"), Err(HandleProblem::UnderscoreAtEnd));
        assert_eq!(check_handle("m__n"), Err(HandleProblem::TooManyUnderscores));
        assert_eq!(check_handle("moon boy"), Err(HandleProblem::BadCharacter));
        assert_eq!(check_handle("Moon"), Err(HandleProblem::BadStart));
    }

    #[test]
    fn f09_the_account_key_matches_the_sql_derivation() {
        let id = Uuid::parse_str("0123456789abcdef0123456789abcdef").unwrap();
        assert_eq!(account_key(id), 0x0012_3456_789a_bcde);
        assert_eq!(
            account_key(Uuid::nil()),
            0,
            "the platform row's key is zero"
        );
        let fresh = account_key(Uuid::new_v4());
        assert!((0..(1_i64 << 60)).contains(&fresh));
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
