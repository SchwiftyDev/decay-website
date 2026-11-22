//! Compiled-in migration inventory and web-schema invariants.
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
];

/// Concatenated migration SQL for structural checks.
#[must_use]
pub fn migration_sql() -> String {
    MIGRATIONS
        .iter()
        .map(|(_, sql)| *sql)
        .collect::<Vec<_>>()
        .join("\n")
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
#[must_use]
pub fn table_columns(sql: &str) -> Vec<(String, Vec<String>)> {
    let mut tables = Vec::new();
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(tables.contains(&"experience".to_owned()));
        assert!(tables.contains(&"storage_object".to_owned()));
        assert!(tables.contains(&"storage_reservation".to_owned()));
        assert!(tables.contains(&"device_code".to_owned()));
        assert!(tables.contains(&"device_chain".to_owned()));
        assert!(tables.contains(&"launch_code".to_owned()));
        assert!(tables.contains(&"presence".to_owned()));
        assert!(tables.contains(&"game_daily".to_owned()));
    }
}
