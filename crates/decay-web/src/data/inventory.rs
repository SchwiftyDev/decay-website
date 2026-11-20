//! Field inventory (W23).
//!
//! Every column has a purpose, a retention rule and a deletion path. The test
//! compares this inventory to the migrations, so adding a column without
//! describing it fails CI before it can collect data.
//!
//! @requirements F-23

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::error::{Error, Result};

/// Inventory file.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    /// Schema version.
    pub version: u32,
    /// Tables.
    #[serde(rename = "table", default)]
    pub tables: Vec<TableInventory>,
}

/// One table and its fields.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableInventory {
    /// Table name.
    pub name: String,
    /// Retention rule.
    pub retention: String,
    /// Deletion path.
    pub deletion: String,
    /// Columns.
    #[serde(rename = "column", default)]
    pub columns: Vec<ColumnInventory>,
}

/// One field.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColumnInventory {
    /// Column name.
    pub name: String,
    /// Why it exists.
    pub purpose: String,
}

impl Inventory {
    /// Parse the compiled-in inventory.
    pub fn builtin() -> Result<Self> {
        Self::from_toml(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../spec/data-inventory.toml"
        )))
    }

    /// Parse a TOML document.
    pub fn from_toml(text: &str) -> Result<Self> {
        let inventory: Self = toml::from_str(text)
            .map_err(|error| Error::Parse(format!("invalid data inventory: {error}")))?;
        for table in &inventory.tables {
            if table.name.trim().is_empty()
                || table.retention.trim().is_empty()
                || table.deletion.trim().is_empty()
            {
                return Err(Error::Parse(format!(
                    "inventory entry {} is incomplete",
                    table.name
                )));
            }
            for column in &table.columns {
                if column.name.trim().is_empty() || column.purpose.trim().is_empty() {
                    return Err(Error::Parse(format!(
                        "inventory column {}.{} is incomplete",
                        table.name, column.name
                    )));
                }
            }
        }
        Ok(inventory)
    }

    /// Table name to sorted column names.
    #[must_use]
    pub fn columns_by_table(&self) -> BTreeMap<String, Vec<String>> {
        self.tables
            .iter()
            .map(|table| {
                let mut columns: Vec<String> = table
                    .columns
                    .iter()
                    .map(|column| column.name.clone())
                    .collect();
                columns.sort();
                (table.name.clone(), columns)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::schema;

    #[test]
    fn f23_every_table_column_is_inventoried() {
        let inventory = Inventory::builtin().unwrap();
        let documented = inventory.columns_by_table();
        let migrations = schema::table_columns(&schema::migration_sql());
        assert_eq!(documented.len(), migrations.len());
        for (table, mut columns) in migrations {
            columns.sort();
            let entry = documented
                .get(&table)
                .unwrap_or_else(|| panic!("table {table} is not inventoried"));
            assert_eq!(entry, &columns, "column inventory mismatch for {table}");
        }
    }

    #[test]
    fn f23_inventory_entries_are_complete() {
        let inventory = Inventory::builtin().unwrap();
        assert_eq!(inventory.version, 1);
        for table in &inventory.tables {
            assert!(!table.retention.is_empty());
            assert!(!table.deletion.is_empty());
            assert!(!table.columns.is_empty());
        }
    }
}
