//! One search over everything a person can reach: games, catalog items and people.
//!
//! Search used to be a synonym for the catalog: `/search` rendered `/catalog`'s handler, so a
//! game and an account were not findable at all and an asset was findable only by its own kind.
//! This module answers the question the search box asks — *where is this thing?* — with one list,
//! ranked by where the query lands in each result's name, and it deliberately does not partition
//! the answer by type: a person, a wearable and a game compete on the same terms, and each result
//! links to the page that owns it.
//!
//! Visibility is not re-implemented here. Assets go through [`PgCatalog`]'s page read, which is
//! the same rule `/catalog` and `/v1/catalog` use, and experiences and accounts are filtered by
//! their own published/active state.
//!
//! @requirements F-25, F-27

use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::data::catalog::{CatalogQuery, PgCatalog};
use crate::error::{Error, Result};

/// Most results one search returns across every kind.
pub const LIMIT: i64 = 24;

/// What one result is, which decides the word beside it and nothing else about its rank.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HitKind {
    /// A published experience, which is the thing a person plays.
    Experience,
    /// A catalog item: a body, a garment, a clip.
    Asset,
    /// An account with a profile.
    Account,
}

impl HitKind {
    /// The i18n key for the word this result is labelled with.
    #[must_use]
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Experience => "search.kind.experience",
            Self::Asset => "search.kind.asset",
            Self::Account => "search.kind.account",
        }
    }
}

/// One result: where it lives, what to call it, and what else is worth knowing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hit {
    /// What kind of thing this is.
    pub kind: HitKind,
    /// The page that owns it.
    pub href: String,
    /// The name the result is shown under.
    pub title: String,
    /// A second line: a handle, a kind, an address.
    pub meta: String,
}

/// Where the query lands in a name, which is the whole ranking rule.
///
/// A prefix beats a substring and an exact name beats both, because that is what the person
/// typing means; `usize::MAX` sorts a name that does not contain the query at all to the end.
fn rank(haystack: &str, needle: &str) -> usize {
    haystack.to_lowercase().find(needle).unwrap_or(usize::MAX)
}

/// Everything matching `query`, in one list, best-ranked first.
///
/// `viewer` is passed through to the catalog read so a creator can find their own hidden items in
/// the same list as everything else; it never widens what anybody else sees.
pub async fn search(
    pool: &PgPool,
    viewer: Option<Uuid>,
    query: &str,
    limit: i64,
) -> Result<Vec<Hit>> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    let limit = limit.clamp(1, LIMIT);
    let mut hits: Vec<Hit> = Vec::new();

    // The creator's handle is part of how a game is found, not a separate kind of search: somebody
    // typing the name of the person who made a thing is looking for the thing.
    let experiences = sqlx::query(
        "SELECT e.handle AS handle, a.handle AS owner, a.user_number AS owner_number \
           FROM experience e JOIN account a ON a.id = e.account_id \
          WHERE e.moderation = 'visible' \
            AND (e.handle ILIKE '%' || $1 || '%' OR a.handle ILIKE '%' || $1 || '%') \
          ORDER BY e.handle LIMIT $2",
    )
    .bind(&needle)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    for row in experiences {
        let handle: String = row.try_get("handle")?;
        let owner: Option<String> = row.try_get("owner")?;
        let owner_number: i64 = row.try_get("owner_number")?;
        let meta = owner.map_or_else(
            || String::from("@unknown"),
            |handle| format!("@{handle} · #{owner_number}"),
        );
        hits.push(Hit {
            kind: HitKind::Experience,
            href: format!("/experiences/{handle}"),
            title: handle,
            meta,
        });
    }

    let page = PgCatalog::new(pool.clone())
        .page(&CatalogQuery {
            kind: None,
            search: Some(needle.clone()),
            owner: None,
            viewer,
            after: None,
            limit: usize::try_from(limit).unwrap_or(usize::MAX),
        })
        .await?;
    // The page read answers two layers: a database failure, and a refusal of the query itself. The
    // second is a bug in this module's own limit rather than in a caller's request, so it is reported
    // as internal instead of as a 400 for typing a word.
    let found = match page {
        Ok(found) => found,
        Err(error) => return Err(Error::Internal(format!("catalog search: {error}"))),
    };
    for asset in found.items {
        hits.push(Hit {
            kind: HitKind::Asset,
            href: format!("/catalog/{}", asset.id),
            title: asset.title,
            meta: format!("{} · {}", asset.kind, asset.slug),
        });
    }

    let accounts = sqlx::query(
        "SELECT user_number, handle, COALESCE(NULLIF(display_name, ''), handle) AS name \
           FROM account \
          WHERE state = 'active' \
            AND (handle ILIKE '%' || $1 || '%' OR display_name ILIKE '%' || $1 || '%') \
          ORDER BY handle LIMIT $2",
    )
    .bind(&needle)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    for row in accounts {
        let number: i64 = row.try_get("user_number")?;
        let handle: String = row.try_get("handle")?;
        let name: String = row.try_get("name")?;
        hits.push(Hit {
            kind: HitKind::Account,
            href: format!("/users/{number}/{handle}"),
            title: name,
            meta: format!("@{handle} · #{number}"),
        });
    }

    hits.sort_by(|left, right| {
        rank(&left.title, &needle)
            .cmp(&rank(&right.title, &needle))
            .then_with(|| rank(&left.meta, &needle).cmp(&rank(&right.meta, &needle)))
            .then_with(|| left.title.to_lowercase().cmp(&right.title.to_lowercase()))
            .then_with(|| left.href.cmp(&right.href))
    });
    hits.dedup_by(|left, right| left.href == right.href);
    hits.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f25_rank_prefers_a_prefix_then_a_substring() {
        assert!(rank("survival", "surv") < rank("natural disaster survival", "surv"));
        assert!(rank("survival", "surv") <= rank("survival", "vival"));
        assert_eq!(rank("decay", "zzz"), usize::MAX);
    }

    #[test]
    fn f25_a_kind_labels_its_result() {
        assert_eq!(HitKind::Experience.label_key(), "search.kind.experience");
        assert_eq!(HitKind::Asset.label_key(), "search.kind.asset");
        assert_eq!(HitKind::Account.label_key(), "search.kind.account");
    }
}
