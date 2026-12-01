//! Compiled-in migration inventory and web-schema invariants.
//!
//! The inventory is the only list of migrations the build knows about, so a file that exists in
//! `migrations/` and is missing here is invisible to every structural test. `f09_inventory_matches_the_directory`
//! is the lane that notices.
//!
//! @requirements F-09

/// Migration files, in order. The `migrate` command embeds the same directory.
pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_foundation.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0001_foundation.sql"
        )),
    ),
    (
        "0002_identity.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0002_identity.sql"
        )),
    ),
    (
        "0003_storage.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0003_storage.sql"
        )),
    ),
    (
        "0004_device.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0004_device.sql"
        )),
    ),
    (
        "0005_play.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0005_play.sql"
        )),
    ),
    (
        "0006_presence.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0006_presence.sql"
        )),
    ),
    (
        "0007_analytics.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0007_analytics.sql"
        )),
    ),
    (
        "0008_identity.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0008_identity.sql"
        )),
    ),
    (
        "0009_discord_identity.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0009_discord_identity.sql"
        )),
    ),
    (
        "0010_profile.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0010_profile.sql"
        )),
    ),
    (
        "0011_user_number.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0011_user_number.sql"
        )),
    ),
    (
        "0012_handle_rules.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0012_handle_rules.sql"
        )),
    ),
    (
        "0013_platform_identity.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0013_platform_identity.sql"
        )),
    ),
    (
        "0014_asset_spine.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0014_asset_spine.sql"
        )),
    ),
    (
        "0015_avatar.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0015_avatar.sql"
        )),
    ),
    (
        "0016_friendship.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0016_friendship.sql"
        )),
    ),
    (
        "0017_follow.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0017_follow.sql"
        )),
    ),
    (
        "0018_favourite.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0018_favourite.sql"
        )),
    ),
    (
        "0019_erasure_integrity.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0019_erasure_integrity.sql"
        )),
    ),
    (
        "0020_content_window_units.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0020_content_window_units.sql"
        )),
    ),
    (
        "0021_experience_manifest.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0021_experience_manifest.sql"
        )),
    ),
    (
        "0022_manifest_retention.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0022_manifest_retention.sql"
        )),
    ),
    (
        "0023_experience_hosting.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0023_experience_hosting.sql"
        )),
    ),
    (
        "0024_rename_experience_to_game.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0024_rename_experience_to_game.sql"
        )),
    ),
    (
        "0025_game_number.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0025_game_number.sql"
        )),
    ),
    (
        "0026_storage_functions_after_rename.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0026_storage_functions_after_rename.sql"
        )),
    ),
    (
        "0027_head_facts.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0027_head_facts.sql"
        )),
    ),
    (
        "0028_empty_objects.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0028_empty_objects.sql"
        )),
    ),
    (
        "0029_manifest_rollback.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0029_manifest_rollback.sql"
        )),
    ),
    (
        "0030_game_listing.sql",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../migrations/0030_game_listing.sql"
        )),
    ),
];

/// Concatenated migration SQL for structural checks.
#[must_use]
/// **The schema this build means, which is its history with the rename applied.** A migration is applied once and is
/// never rewritten, so the files that created a table still use the word the product used then and `0024` renames
/// every one of them. This joins them and applies the same rename to the text, so a caller can name what the schema
/// means today without pretending the older files say it.
pub fn migration_sql() -> String {
    MIGRATIONS
        .iter()
        .map(|(_, sql)| *sql)
        .collect::<Vec<_>>()
        .join("\n")
        .replace("experience", "game")
}

/// Extract table names from `CREATE TABLE` statements.
#[must_use]
pub fn table_names(sql: &str) -> Vec<String> {
    sql.lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix("CREATE TABLE ")?;
            let name = rest
                .trim_end_matches('(')
                .split_whitespace()
                .next()?
                .trim_matches('"');
            Some(name.to_owned())
        })
        .collect()
}

/// Extract columns per table from the deliberately simple migration format.
///
/// `CREATE TABLE` blocks are read line by line, and `ALTER TABLE ... ADD COLUMN` is appended to
/// the table it names. Migrations in this tree add columns in both ways (0010 adds the profile
/// fields, 0011 the user number, 0013 the account key), and an inventory that only saw the first
/// shape would silently miss every later one.
#[must_use]
pub fn table_columns(sql: &str) -> Vec<(String, Vec<String>)> {
    let mut tables: Vec<(String, Vec<String>)> = Vec::new();
    let mut current: Option<(String, Vec<String>)> = None;
    for line in sql.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("CREATE TABLE ") {
            let name = rest
                .trim_end_matches('(')
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .trim_matches('"')
                .to_owned();
            current = Some((name, Vec::new()));
            continue;
        }
        if line == ");" {
            if let Some(table) = current.take() {
                tables.push(table);
            }
            continue;
        }
        if let Some(column) = added_column(line) {
            if let Some((_, columns)) = tables.iter_mut().find(|(name, _)| name == &column.0)
                && !columns.contains(&column.1)
            {
                columns.push(column.1);
            }
            continue;
        }
        if let Some((_, columns)) = current.as_mut() {
            if line.is_empty() || line.starts_with("--") {
                continue;
            }
            let upper = line.to_ascii_uppercase();
            if upper.starts_with("PRIMARY KEY")
                || upper.starts_with("UNIQUE")
                || upper.starts_with("CONSTRAINT")
                || upper.starts_with("FOREIGN KEY")
                || upper.starts_with("CHECK")
            {
                continue;
            }
            if let Some(column) = line.split_whitespace().next() {
                columns.push(column.trim_matches('"').to_owned());
            }
        }
    }
    tables
}

/// `(table, column)` when the line is an `ALTER TABLE ... ADD COLUMN`.
fn added_column(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("ALTER TABLE ")?;
    let words: Vec<&str> = rest.split_whitespace().collect();
    let table = words.first()?.trim_matches('"').to_owned();
    // Only `ADD [COLUMN] name`; `ALTER COLUMN name SET ...` and `DROP CONSTRAINT` are not new
    // columns, and counting them would duplicate the inventory.
    let position = words
        .iter()
        .position(|word| word.eq_ignore_ascii_case("ADD"))?;
    let mut index = position + 1;
    if words.get(index)?.eq_ignore_ascii_case("COLUMN") {
        index += 1;
    }
    let column = words.get(index)?.trim_matches('"').to_owned();
    // `ADD CONSTRAINT`, `ADD PRIMARY KEY`, `ADD UNIQUE` and `ADD CHECK` are constraints, not
    // columns; an inventory that counted them would demand a purpose for a constraint name.
    if matches!(
        column.to_ascii_uppercase().as_str(),
        "CONSTRAINT" | "PRIMARY" | "UNIQUE" | "CHECK" | "FOREIGN"
    ) {
        return None;
    }
    Some((table, column))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory_migrations() -> Vec<String> {
        let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations");
        let mut names: Vec<String> = std::fs::read_dir(directory)
            .unwrap()
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                if path.extension()? != "sql" {
                    return None;
                }
                Some(path.file_name()?.to_string_lossy().into_owned())
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn f09_inventory_matches_the_directory() {
        let listed: Vec<String> = MIGRATIONS
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect();
        assert_eq!(
            listed,
            directory_migrations(),
            "the compiled inventory and migrations/ disagree; a missing file is invisible to every schema test"
        );
    }

    #[test]
    fn f09_migration_numbers_are_contiguous_from_one() {
        for (expected, (name, _)) in MIGRATIONS.iter().enumerate() {
            let number = name
                .get(..4)
                .and_then(|prefix| prefix.parse::<usize>().ok())
                .unwrap_or_default();
            assert_eq!(number, expected + 1, "gap or out-of-order migration {name}");
        }
    }

    #[test]
    fn f09_account_key_is_the_first_fifteen_hex_digits() {
        let sql = migration_sql();
        assert!(
            sql.contains("substr(replace(id::text, '-', ''), 1, 15))::bit(60)::bigint"),
            "the SQL derivation must be the same 60 bits the engine computes"
        );
        assert!(sql.contains("account_key_platform_only"));
        assert!(sql.contains("CHECK (role = 'system' OR account_key <> 0)"));
    }

    #[test]
    fn f09_platform_account_cannot_be_promoted_deleted_or_renamed() {
        let sql = migration_sql();
        assert!(sql.contains("no account can be promoted to the platform account"));
        assert!(sql.contains("cannot be deleted, closed, renamed or renumbered"));
        assert!(
            sql.contains(
                "CHECK ((role = 'system') = (id = '00000000-0000-0000-0000-000000000001'))"
            )
        );
    }

    #[test]
    fn f09_web_schema_has_no_ledger() {
        let sql = migration_sql();
        for table in table_names(&sql) {
            let lower = table.to_ascii_lowercase();
            assert!(!lower.contains("ledger"), "web schema table: {table}");
            assert!(!lower.contains("balance"), "web schema table: {table}");
            assert!(!lower.contains("wallet"), "web schema table: {table}");
            assert!(!lower.contains("inventory"), "web schema table: {table}");
        }
        let tables = table_names(&sql);
        assert!(tables.contains(&"web_session".to_owned()));
        assert!(tables.contains(&"outbox".to_owned()));
        assert!(tables.contains(&"idempotency_key".to_owned()));
        assert!(tables.contains(&"audit_log".to_owned()));
        assert!(tables.contains(&"account".to_owned()));
        assert!(tables.contains(&"account_credential".to_owned()));
        assert!(tables.contains(&"recovery_code".to_owned()));
        assert!(tables.contains(&"budget_meter".to_owned()));
        assert!(tables.contains(&"game".to_owned()));
        assert!(tables.contains(&"storage_object".to_owned()));
        assert!(tables.contains(&"storage_reservation".to_owned()));
        assert!(tables.contains(&"device_code".to_owned()));
        assert!(tables.contains(&"device_chain".to_owned()));
        assert!(tables.contains(&"launch_code".to_owned()));
        assert!(tables.contains(&"presence".to_owned()));
        assert!(tables.contains(&"game_daily".to_owned()));
        assert!(tables.contains(&"user_number_redirect".to_owned()));
    }

    #[test]
    fn f25_the_asset_spine_deduplicates_bytes_and_scopes_slugs() {
        let sql = migration_sql();
        assert!(
            sql.contains("UNIQUE (account_id, slug)"),
            "a slug is unique per owner, not globally"
        );
        assert!(sql.contains("PRIMARY KEY (asset_id, version)"));
        assert!(
            sql.contains("ON CONFLICT (hash) DO UPDATE"),
            "a second wearer of the same bytes must add a reference, not a row"
        );
        assert!(sql.contains("refcount = content_object.refcount + 1"));
        assert!(sql.contains("CREATE VIEW game_published"));
        assert!(sql.contains("FUNCTION asset_rename"));
        for table in [
            "asset",
            "asset_version",
            "asset_slug_history",
            "content_object",
        ] {
            assert!(table_names(&sql).contains(&table.to_owned()), "{table}");
        }
        // `wear_channel` is still empty: a kind is a permanent contract and nobody has authored a channel yet. The
        // four `asset_kind` rows are the first authored contracts, and they are what D7 needs - a game is installed
        // from a head, a body resolved onto a rig, a pack equipped by a humanoid's states, a garment worn at a joint.
        // Publishing is the thing that authors the `game` one, which is why the row exists before a release.
        assert!(
            !sql.contains("INSERT INTO wear_channel"),
            "wear_channel is empty until the cooker or Insert populates it"
        );
        for kind in ["'game'", "'body'", "'animation'", "'garment'"] {
            assert!(
                sql.contains(&format!("VALUES\n    ({kind}")) || sql.contains(&format!("({kind},")),
                "the first-party kind {kind} is missing from the registry"
            );
        }
        assert!(
            !sql.contains("CREATE TABLE entitlement"),
            "the entitlement ledger is not a web table; D1 must not grow one"
        );
    }

    #[test]
    fn f26_the_avatar_tables_deduplicate_by_hash_and_release_after_grace() {
        let sql = migration_sql();
        for table in ["avatar_look", "avatar", "avatar_revision", "avatar_preset"] {
            assert!(table_names(&sql).contains(&table.to_owned()), "{table}");
        }
        assert!(sql.contains("ALTER TABLE game ADD COLUMN look_hash"));
        assert!(
            sql.contains("reclaim_after = p_now + 604800"),
            "an unreferenced look starts the same seven day window as a content object"
        );
        assert!(sql.contains("avatar_look_references"));
        assert!(
            sql.contains("AFTER INSERT OR UPDATE OR DELETE ON avatar"),
            "an account erase must release the looks its cascade drops"
        );
        assert!(sql.contains("CREATE FUNCTION avatar_look_sweep"));
        assert!(
            !sql.contains("preview_bytes"),
            "the preview is a local cache, not a shared column"
        );
    }

    #[test]
    fn f09_altered_columns_are_visible_to_the_inventory() {
        let sql = migration_sql();
        let account = table_columns(&sql)
            .into_iter()
            .find(|(table, _)| table == "account")
            .map(|(_, columns)| columns)
            .unwrap();
        for column in [
            "display_name",
            "date_of_birth",
            "user_number",
            "account_key",
        ] {
            assert!(account.contains(&column.to_owned()), "account.{column}");
        }
    }
}
