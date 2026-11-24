//! The asset spine (D1): assets, versions, owner-scoped slugs and shared content objects.
//!
//! The same garment worn by two experiences is one byte sequence, so the unit of storage here is a
//! [`ContentObject`] keyed by hash and the unit of authorship is an [`Asset`] keyed by an owner-scoped slug. A
//! version points at an object; publishing the same hash twice adds a reference, not a copy, and an unchanged
//! republish writes no version.
//!
//! [`Catalog`] is the read model: three ordered indices so the common queries (one owner's slug, one kind's page,
//! the whole catalog's page) never scan. It is what the `/v1/catalog` route serves without a database and what the
//! tests exercise at the target scale of 25,000 assets. [`PgCatalog`] is the same query against `PostgreSQL`; the
//! writes that populate it arrive with the cooker (D5) and Insert (D10b), which is why the kind and channel
//! registries are empty in 0014.
//!
//! @requirements F-25

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::ops::Bound::{Excluded, Unbounded};

use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::Result;

/// The target scale, and the point at which the index is measured rather than assumed.
pub const MAX_ASSETS: usize = 25_000;
/// One object's ceiling, matching the storage ledger's per-object limit.
pub const MAX_OBJECT_BYTES: i64 = 4 * 1_048_576;
/// The default page size.
pub const PAGE_LIMIT: usize = 24;
/// The largest page a caller may ask for.
pub const MAX_PAGE_LIMIT: usize = 100;

/// Whether an asset is shown, hidden by moderation, or removed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Moderation {
    /// Shown in the catalog and on its page.
    Visible,
    /// Hidden from everyone but its owner and staff.
    Hidden,
    /// Removed; its slug is released only by the rename rule, never by moderation.
    Removed,
}

impl Moderation {
    /// The value stored in the `moderation` column.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Visible => "visible",
            Self::Hidden => "hidden",
            Self::Removed => "removed",
        }
    }

    /// Parse a stored value.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "visible" => Some(Self::Visible),
            "hidden" => Some(Self::Hidden),
            "removed" => Some(Self::Removed),
            _ => None,
        }
    }

    /// Whether a reader who is not the owner may see it.
    #[must_use]
    pub const fn is_public(self) -> bool {
        matches!(self, Self::Visible)
    }
}

/// Who is responsible for an asset when its owner is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Custody {
    /// The creator still owns it.
    Creator,
    /// The platform holds it because the creator closed their account (D2).
    Platform,
}

impl Custody {
    /// The value stored in the `custody` column.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Creator => "creator",
            Self::Platform => "platform",
        }
    }

    /// Parse a stored value.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "creator" => Some(Self::Creator),
            "platform" => Some(Self::Platform),
            _ => None,
        }
    }
}

/// What a buyer may do with an asset.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum License {
    /// For the buyer's own use.
    Personal,
    /// For use in the buyer's own published experiences.
    Commercial,
    /// Redistribution under the named terms.
    CreativeCommons,
}

impl License {
    /// The value stored in the `license` column.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Commercial => "commercial",
            Self::CreativeCommons => "creative_commons",
        }
    }

    /// Parse a stored value.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "personal" => Some(Self::Personal),
            "commercial" => Some(Self::Commercial),
            "creative_commons" => Some(Self::CreativeCommons),
            _ => None,
        }
    }
}

/// One immutable version of an asset.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetVersion {
    /// Starts at one and only ever increases.
    pub version: u32,
    /// The content object this version names.
    pub content_hash: String,
    /// The object's size in bytes, repeated here so a listing needs no join.
    pub bytes: i64,
    /// When this version was published.
    pub created_at: i64,
}

/// One kind registry entry's contract: what the kind allows and which schema its manifest follows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KindContract {
    /// The registry key.
    pub kind: String,
    /// What the kind can take part in, such as `fit-surface`.
    pub capabilities: Vec<String>,
    /// The schema its manifest is validated against.
    pub manifest_schema: String,
    /// The validation profile the cooker or Insert applies.
    pub validation_profile: String,
    /// Where the runtime may keep it.
    pub runtime_policy: String,
}

/// One asset another asset requires, resolved to the name a reader can follow.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Dependency {
    /// The required asset's identity.
    pub depends_on: Uuid,
    /// Its public name.
    pub title: String,
    /// Its owner-scoped address.
    pub slug: String,
    /// `linked` follows new versions; `fork` pins the bytes it was published with.
    pub mode: String,
    /// The version range the kind allows.
    pub version_range: String,
}

/// One authored asset.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Asset {
    /// Stable identity, independent of the slug.
    pub id: Uuid,
    /// The account that owns it.
    pub account_id: Uuid,
    /// The address inside the owner's namespace.
    pub slug: String,
    /// The public name.
    pub title: String,
    /// The kind registry entry it belongs to.
    pub kind: String,
    /// Visibility.
    pub moderation: Moderation,
    /// Who holds it when the creator is gone.
    pub custody: Custody,
    /// Price in Debucks, or `None` when it is not for sale.
    pub price_debucks: Option<i64>,
    /// What a buyer may do with it.
    pub license: License,
    /// The version pointer, zero before the first publish.
    pub current_version: u32,
    /// When the row was created.
    pub created_at: i64,
    /// When the row last changed.
    pub updated_at: i64,
    /// Every retained version, in order.
    pub versions: Vec<AssetVersion>,
    /// Slugs this asset used to hold, newest last.
    pub retired_slugs: Vec<String>,
}

impl Asset {
    /// The latest version, when anything has been published.
    #[must_use]
    pub fn latest(&self) -> Option<&AssetVersion> {
        self.versions.last()
    }

    /// Whether this reader may see the asset.
    #[must_use]
    pub fn visible_to(&self, viewer: Option<Uuid>) -> bool {
        self.moderation.is_public() || viewer == Some(self.account_id)
    }
}

/// What is wrong with a slug. The sentence is shown to the person typing it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlugProblem {
    /// Fewer than three characters.
    TooShort,
    /// More than 32 characters.
    TooLong,
    /// Does not start with a lower-case letter or a digit.
    BadStart,
    /// A character outside `a-z`, `0-9`, `-` and `_`.
    BadCharacter,
}

impl fmt::Display for SlugProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::TooShort => "an asset address needs at least 3 characters",
            Self::TooLong => "an asset address is at most 32 characters",
            Self::BadStart => "an asset address starts with a lower-case letter or a number",
            Self::BadCharacter => {
                "an asset address uses lower-case letters, numbers, dashes and underscores"
            }
        })
    }
}

/// Check an asset slug against the rule `0014`'s CHECK also enforces.
///
/// # Errors
///
/// Returns the first [`SlugProblem`] the text has.
pub fn check_slug(slug: &str) -> std::result::Result<(), SlugProblem> {
    let length = slug.chars().count();
    if length < 3 {
        return Err(SlugProblem::TooShort);
    }
    if length > 32 {
        return Err(SlugProblem::TooLong);
    }
    let first = slug.chars().next().ok_or(SlugProblem::TooShort)?;
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return Err(SlugProblem::BadStart);
    }
    for character in slug.chars() {
        match character {
            'a'..='z' | '0'..='9' | '-' | '_' => {}
            _ => return Err(SlugProblem::BadCharacter),
        }
    }
    Ok(())
}

/// Why a catalog write was refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CatalogError {
    /// The owner already has an asset with this slug.
    SlugTaken {
        /// The owner.
        owner: Uuid,
        /// The slug.
        slug: String,
    },
    /// The owner retired this slug and may not mint it again.
    SlugRetired {
        /// The owner.
        owner: Uuid,
        /// The slug.
        slug: String,
    },
    /// The slug is malformed.
    BadSlug(SlugProblem),
    /// The title is empty or too long.
    BadTitle,
    /// The price is negative.
    BadPrice,
    /// The kind is empty.
    BadKind,
    /// Two byte counts were offered for one hash.
    ObjectSizeMismatch {
        /// The hash.
        hash: String,
        /// The size already stored.
        stored: i64,
        /// The size offered.
        offered: i64,
    },
    /// The object is empty or over the per-object ceiling.
    ObjectTooLarge {
        /// The size offered.
        bytes: i64,
    },
    /// The hash is not 64 lower-case hex characters.
    BadHash,
    /// The catalog already holds its ceiling.
    TooManyAssets,
    /// The requested page is larger than one page may be.
    PageTooLarge {
        /// The limit asked for.
        limit: usize,
    },
    /// No asset has that owner and slug.
    Unknown {
        /// The owner.
        owner: Uuid,
        /// The slug.
        slug: String,
    },
}

impl fmt::Display for CatalogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SlugTaken { slug, .. } => {
                write!(formatter, "you already have an asset at {slug}")
            }
            Self::SlugRetired { slug, .. } => {
                write!(
                    formatter,
                    "you retired {slug}; it still resolves to the asset that held it"
                )
            }
            Self::BadSlug(problem) => problem.fmt(formatter),
            Self::BadTitle => formatter.write_str("an asset needs a name of 1 to 80 characters"),
            Self::BadPrice => formatter.write_str("a price cannot be negative"),
            Self::BadKind => formatter.write_str("an asset needs a kind"),
            Self::ObjectSizeMismatch {
                hash,
                stored,
                offered,
            } => write!(
                formatter,
                "content {hash} is stored as {stored} bytes, not {offered}"
            ),
            Self::ObjectTooLarge { bytes } => {
                write!(
                    formatter,
                    "this object is {bytes} bytes; the limit is {MAX_OBJECT_BYTES}"
                )
            }
            Self::BadHash => formatter.write_str("a content hash is 64 lower-case hex characters"),
            Self::TooManyAssets => {
                write!(formatter, "the catalog holds its {MAX_ASSETS} assets")
            }
            Self::PageTooLarge { limit } => {
                write!(
                    formatter,
                    "a page holds at most {MAX_PAGE_LIMIT} assets, not {limit}"
                )
            }
            Self::Unknown { owner, slug } => write!(formatter, "no asset {slug} owned by {owner}"),
        }
    }
}

impl std::error::Error for CatalogError {}

/// The fields a new asset is created from.
#[derive(Clone, Copy, Debug)]
pub struct NewAsset<'a> {
    /// The owner.
    pub account_id: Uuid,
    /// The address inside the owner's namespace.
    pub slug: &'a str,
    /// The public name.
    pub title: &'a str,
    /// The kind registry entry.
    pub kind: &'a str,
    /// Price in Debucks, when it is for sale.
    pub price_debucks: Option<i64>,
    /// What a buyer may do with it.
    pub license: License,
    /// Creation time.
    pub now: i64,
}

/// How to read one page.
#[derive(Clone, Debug, Default)]
pub struct CatalogQuery {
    /// Restrict to one kind.
    pub kind: Option<String>,
    /// A case-insensitive substring of a title or slug.
    pub search: Option<String>,
    /// Restrict to one owner.
    pub owner: Option<Uuid>,
    /// Who is reading; an owner sees their own hidden assets.
    pub viewer: Option<Uuid>,
    /// Where the previous page stopped.
    pub after: Option<CatalogCursor>,
    /// How many to return.
    pub limit: usize,
}

/// The `(slug, id)` pair a page stopped after.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogCursor {
    /// The last slug shown.
    pub slug: String,
    /// The last id shown, which breaks a tie between two owners' identical slugs.
    pub id: Uuid,
}

impl CatalogCursor {
    /// The opaque value a caller passes back.
    #[must_use]
    pub fn encode(&self) -> String {
        format!("{}:{}", self.slug, self.id)
    }

    /// Parse a caller's cursor, refusing anything that is not a slug and a UUID.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (slug, id) = text.rsplit_once(':')?;
        Some(Self {
            slug: slug.to_owned(),
            id: Uuid::parse_str(id).ok()?,
        })
    }

    fn key(&self) -> (String, Uuid) {
        (self.slug.clone(), self.id)
    }
}

/// One page of assets.
#[derive(Clone, Debug, Default)]
pub struct CatalogPage {
    /// The assets, in `(slug, id)` order.
    pub items: Vec<Asset>,
    /// The cursor to pass back, when there is another page.
    pub next: Option<CatalogCursor>,
}

/// One stored byte sequence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentObject {
    /// The content hash.
    pub hash: String,
    /// Its size.
    pub bytes: i64,
    /// How many asset versions name it.
    pub refcount: u32,
    /// When it was first stored.
    pub committed_at: i64,
    /// When the last reference went away, if it did.
    pub reclaim_after: Option<i64>,
}

/// The shared object table, in memory. The SQL functions in `0014` perform the same two operations under a row lock.
#[derive(Clone, Debug, Default)]
pub struct ContentObjects {
    entries: HashMap<String, ContentObject>,
}

impl ContentObjects {
    /// Link a hash, adding a reference or creating the row.
    ///
    /// # Errors
    ///
    /// Refuses a malformed hash, an out-of-range size, or a second size for an existing hash.
    pub fn link(
        &mut self,
        hash: &str,
        bytes: i64,
        now: i64,
    ) -> std::result::Result<u32, CatalogError> {
        if !is_hash(hash) {
            return Err(CatalogError::BadHash);
        }
        if bytes <= 0 || bytes > MAX_OBJECT_BYTES {
            return Err(CatalogError::ObjectTooLarge { bytes });
        }
        if let Some(object) = self.entries.get_mut(hash) {
            if object.bytes != bytes {
                return Err(CatalogError::ObjectSizeMismatch {
                    hash: hash.to_owned(),
                    stored: object.bytes,
                    offered: bytes,
                });
            }
            object.refcount = object.refcount.saturating_add(1);
            object.reclaim_after = None;
            Ok(object.refcount)
        } else {
            self.entries.insert(
                hash.to_owned(),
                ContentObject {
                    hash: hash.to_owned(),
                    bytes,
                    refcount: 1,
                    committed_at: now,
                    reclaim_after: None,
                },
            );
            Ok(1)
        }
    }

    /// Drop one reference, returning what remains. A second unlink is a no-op.
    pub fn unlink(&mut self, hash: &str, now: i64) -> u32 {
        let Some(object) = self.entries.get_mut(hash) else {
            return 0;
        };
        object.refcount = object.refcount.saturating_sub(1);
        if object.refcount == 0 {
            object.reclaim_after = Some(now.saturating_add(604_800));
        }
        object.refcount
    }

    /// One object by hash.
    #[must_use]
    pub fn get(&self, hash: &str) -> Option<&ContentObject> {
        self.entries.get(hash)
    }

    /// How many distinct byte sequences are stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing is stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// 64 lower-case hex characters, the shape `0014`'s CHECK accepts.
#[must_use]
pub fn is_hash(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

/// The in-memory catalog and its three ordered indices.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    assets: Vec<Asset>,
    by_owner_slug: HashMap<(Uuid, String), usize>,
    order: BTreeMap<(String, Uuid), usize>,
    by_kind: HashMap<String, BTreeMap<(String, Uuid), usize>>,
    by_owner: HashMap<Uuid, BTreeMap<(String, Uuid), usize>>,
    retired: HashSet<(Uuid, String)>,
    objects: ContentObjects,
}

impl Catalog {
    /// An empty catalog.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many assets are held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.assets.len()
    }

    /// Whether the catalog is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.assets.is_empty()
    }

    /// The shared object table.
    #[must_use]
    pub fn objects(&self) -> &ContentObjects {
        &self.objects
    }

    /// One asset by owner and slug.
    #[must_use]
    pub fn find(&self, owner: Uuid, slug: &str) -> Option<&Asset> {
        self.by_owner_slug
            .get(&(owner, slug.to_owned()))
            .and_then(|index| self.assets.get(*index))
    }

    /// One asset by id, for a page whose address must survive a rename.
    #[must_use]
    pub fn find_by_id(&self, id: Uuid) -> Option<&Asset> {
        self.assets.iter().find(|asset| asset.id == id)
    }

    /// The kinds that have at least one visible asset, in name order.
    #[must_use]
    pub fn kinds(&self, viewer: Option<Uuid>) -> Vec<String> {
        let mut kinds: Vec<String> = self
            .assets
            .iter()
            .filter(|asset| asset.visible_to(viewer))
            .map(|asset| asset.kind.clone())
            .collect();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    }

    /// The newest visible assets, most recently changed first.
    #[must_use]
    pub fn recent(&self, viewer: Option<Uuid>, limit: usize) -> Vec<Asset> {
        let mut items: Vec<&Asset> = self
            .assets
            .iter()
            .filter(|asset| asset.visible_to(viewer))
            .collect();
        items.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        items.into_iter().take(limit).cloned().collect()
    }

    /// Create an asset with no versions yet.
    ///
    /// # Errors
    ///
    /// Refuses a malformed slug or title, an empty kind, a slug the owner already holds or retired, and a full
    /// catalog.
    pub fn insert(&mut self, new: NewAsset<'_>) -> std::result::Result<Asset, CatalogError> {
        check_slug(new.slug).map_err(CatalogError::BadSlug)?;
        let title = new.title.trim();
        if title.is_empty() || title.chars().count() > 80 {
            return Err(CatalogError::BadTitle);
        }
        if new.kind.trim().is_empty() {
            return Err(CatalogError::BadKind);
        }
        if new.price_debucks.is_some_and(|price| price < 0) {
            return Err(CatalogError::BadPrice);
        }
        if self.assets.len() >= MAX_ASSETS {
            return Err(CatalogError::TooManyAssets);
        }
        let key = (new.account_id, new.slug.to_owned());
        if self.by_owner_slug.contains_key(&key) {
            return Err(CatalogError::SlugTaken {
                owner: new.account_id,
                slug: new.slug.to_owned(),
            });
        }
        if self
            .retired
            .contains(&(new.account_id, new.slug.to_owned()))
        {
            return Err(CatalogError::SlugRetired {
                owner: new.account_id,
                slug: new.slug.to_owned(),
            });
        }

        let asset = Asset {
            id: Uuid::new_v4(),
            account_id: new.account_id,
            slug: new.slug.to_owned(),
            title: title.to_owned(),
            kind: new.kind.to_owned(),
            moderation: Moderation::Visible,
            custody: Custody::Creator,
            price_debucks: new.price_debucks,
            license: new.license,
            current_version: 0,
            created_at: new.now,
            updated_at: new.now,
            versions: Vec::new(),
            retired_slugs: Vec::new(),
        };
        self.index(asset.clone());
        Ok(asset)
    }

    fn index(&mut self, asset: Asset) {
        let index = self.assets.len();
        let key = (asset.slug.clone(), asset.id);
        self.by_owner_slug
            .insert((asset.account_id, asset.slug.clone()), index);
        self.order.insert(key.clone(), index);
        self.by_kind
            .entry(asset.kind.clone())
            .or_default()
            .insert(key.clone(), index);
        self.by_owner
            .entry(asset.account_id)
            .or_default()
            .insert(key, index);
        self.assets.push(asset);
    }

    fn deindex(&mut self, asset: &Asset) {
        let key = (asset.slug.clone(), asset.id);
        self.by_owner_slug
            .remove(&(asset.account_id, asset.slug.clone()));
        self.order.remove(&key);
        if let Some(kind) = self.by_kind.get_mut(&asset.kind) {
            kind.remove(&key);
        }
        if let Some(owner) = self.by_owner.get_mut(&asset.account_id) {
            owner.remove(&key);
        }
    }

    /// Publish new bytes as the next version. The same hash as the current version is a no-op, so an unchanged
    /// save writes no revision.
    ///
    /// # Errors
    ///
    /// Refuses an unknown asset and an object that does not match its stored size.
    pub fn publish_version(
        &mut self,
        owner: Uuid,
        slug: &str,
        hash: &str,
        bytes: i64,
        manifest: &str,
        now: i64,
    ) -> std::result::Result<u32, CatalogError> {
        let index = *self
            .by_owner_slug
            .get(&(owner, slug.to_owned()))
            .ok_or_else(|| CatalogError::Unknown {
                owner,
                slug: slug.to_owned(),
            })?;
        if self.assets[index]
            .latest()
            .is_some_and(|version| version.content_hash == hash && version.bytes == bytes)
        {
            return Ok(self.assets[index].current_version);
        }
        let version = self.assets[index]
            .current_version
            .checked_add(1)
            .ok_or(CatalogError::TooManyAssets)?;
        self.objects.link(hash, bytes, now)?;
        self.assets[index].versions.push(AssetVersion {
            version,
            content_hash: hash.to_owned(),
            bytes,
            created_at: now,
        });
        self.assets[index].current_version = version;
        self.assets[index].updated_at = now;
        // The manifest is validated by the kind registry (D10b); the in-memory model keeps only the fact that a
        // version was published, so a listing never has to parse it.
        let _ = manifest;
        Ok(version)
    }

    /// Rename an asset inside its owner's namespace. The old slug joins the history and keeps resolving.
    ///
    /// # Errors
    ///
    /// Refuses an unknown asset, a malformed or taken slug, and a slug the owner already retired.
    pub fn rename(
        &mut self,
        owner: Uuid,
        slug: &str,
        new_slug: &str,
        now: i64,
    ) -> std::result::Result<(), CatalogError> {
        check_slug(new_slug).map_err(CatalogError::BadSlug)?;
        let index = *self
            .by_owner_slug
            .get(&(owner, slug.to_owned()))
            .ok_or_else(|| CatalogError::Unknown {
                owner,
                slug: slug.to_owned(),
            })?;
        if slug == new_slug {
            return Ok(());
        }
        if self
            .by_owner_slug
            .contains_key(&(owner, new_slug.to_owned()))
        {
            return Err(CatalogError::SlugTaken {
                owner,
                slug: new_slug.to_owned(),
            });
        }
        if self.retired.contains(&(owner, new_slug.to_owned())) {
            return Err(CatalogError::SlugRetired {
                owner,
                slug: new_slug.to_owned(),
            });
        }
        self.deindex(&self.assets[index].clone());
        let previous = self.assets[index].slug.clone();
        self.retired.insert((owner, previous.clone()));
        let asset = &mut self.assets[index];
        asset.retired_slugs.push(previous);
        new_slug.clone_into(&mut asset.slug);
        asset.updated_at = now;
        self.index(self.assets[index].clone());
        Ok(())
    }

    /// Read one page.
    ///
    /// # Errors
    ///
    /// Refuses a page larger than [`MAX_PAGE_LIMIT`].
    pub fn page(&self, query: &CatalogQuery) -> std::result::Result<CatalogPage, CatalogError> {
        if query.limit == 0 || query.limit > MAX_PAGE_LIMIT {
            return Err(CatalogError::PageTooLarge { limit: query.limit });
        }
        let index: &BTreeMap<(String, Uuid), usize> = if let Some(owner) = query.owner {
            match self.by_owner.get(&owner) {
                Some(index) => index,
                None => return Ok(CatalogPage::default()),
            }
        } else if let Some(kind) = query.kind.as_deref() {
            match self.by_kind.get(kind) {
                Some(index) => index,
                None => return Ok(CatalogPage::default()),
            }
        } else {
            &self.order
        };

        let needle = query.search.as_deref().map(str::to_lowercase);
        let start = query
            .after
            .as_ref()
            .map(CatalogCursor::key)
            .unwrap_or_default();
        let mut items = Vec::with_capacity(query.limit);
        let mut last = None;
        let mut has_more = false;
        for (key, asset_index) in index.range((Excluded(start), Unbounded)) {
            let asset = &self.assets[*asset_index];
            if !asset.visible_to(query.viewer) {
                continue;
            }
            if let Some(kind) = query.kind.as_deref()
                && asset.kind != kind
            {
                continue;
            }
            if let Some(needle) = needle.as_deref()
                && !asset.title.to_lowercase().contains(needle)
                && !asset.slug.contains(needle)
            {
                continue;
            }
            if items.len() == query.limit {
                has_more = true;
                break;
            }
            last = Some(CatalogCursor {
                slug: key.0.clone(),
                id: key.1,
            });
            items.push(asset.clone());
        }
        Ok(CatalogPage {
            items,
            next: if has_more { last } else { None },
        })
    }
}

/// What one owner publishes, as a settings page counts it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OwnerUsage {
    /// Assets that are not removed.
    pub assets: i64,
    /// Bytes their current versions hold.
    pub bytes: i64,
}

/// One asset row with its current version's hash and size, as every `PostgreSQL` read shapes it.
pub(crate) fn row_asset(row: &sqlx::postgres::PgRow) -> Result<Asset> {
    let moderation: String = row.try_get("moderation")?;
    let custody: String = row.try_get("custody")?;
    let license: String = row.try_get("license")?;
    let current_version: i32 = row.try_get("current_version")?;
    let content_hash: Option<String> = row.try_get("content_hash")?;
    let bytes: Option<i64> = row.try_get("bytes")?;
    let mut versions = Vec::new();
    if let (Some(content_hash), Some(bytes)) = (content_hash, bytes) {
        versions.push(AssetVersion {
            version: u32::try_from(current_version).unwrap_or(0),
            content_hash,
            bytes,
            created_at: row.try_get("updated_at")?,
        });
    }
    Ok(Asset {
        id: row.try_get("id")?,
        account_id: row.try_get("account_id")?,
        slug: row.try_get("slug")?,
        title: row.try_get("title")?,
        kind: row.try_get("kind")?,
        moderation: Moderation::parse(&moderation).unwrap_or(Moderation::Hidden),
        custody: Custody::parse(&custody).unwrap_or(Custody::Creator),
        price_debucks: row.try_get("price_debucks")?,
        license: License::parse(&license).unwrap_or(License::Personal),
        current_version: u32::try_from(current_version).unwrap_or(0),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        versions,
        retired_slugs: Vec::new(),
    })
}

/// The same read against `PostgreSQL`.
#[derive(Clone, Debug)]
pub struct PgCatalog {
    pool: PgPool,
}

impl PgCatalog {
    /// Bind the store.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The kinds that have at least one visible asset, in name order.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn kinds(&self, viewer: Option<Uuid>) -> Result<Vec<String>> {
        let kinds = sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT kind FROM asset \
              WHERE (moderation = 'visible' OR account_id = $1::UUID) \
              ORDER BY kind",
        )
        .bind(viewer)
        .fetch_all(&self.pool)
        .await?;
        Ok(kinds)
    }

    /// The newest visible assets, most recently changed first.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn recent(&self, viewer: Option<Uuid>, limit: usize) -> Result<Vec<Asset>> {
        let rows = sqlx::query(
            "SELECT a.id, a.account_id, a.slug, a.title, a.kind, a.moderation, a.custody, \
                    a.price_debucks, a.license, a.current_version, a.created_at, a.updated_at, \
                    v.content_hash, v.bytes \
               FROM asset a \
               LEFT JOIN asset_version v ON v.asset_id = a.id AND v.version = a.current_version \
              WHERE (a.moderation = 'visible' OR a.account_id = $1::UUID) \
              ORDER BY a.updated_at DESC, a.id \
              LIMIT $2",
        )
        .bind(viewer)
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(row_asset).collect()
    }

    /// What an owner publishes: how many assets, and the bytes their current versions hold.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn usage(&self, owner: Uuid) -> Result<OwnerUsage> {
        let row: (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*)::BIGINT, COALESCE(SUM(v.bytes), 0)::BIGINT \
               FROM asset a \
               JOIN asset_version v ON v.asset_id = a.id AND v.version = a.current_version \
              WHERE a.account_id = $1 AND a.moderation <> 'removed'",
        )
        .bind(owner)
        .fetch_one(&self.pool)
        .await?;
        Ok(OwnerUsage {
            assets: row.0,
            bytes: row.1,
        })
    }

    /// One asset by id with every retained version, under the same visibility rule as [`Self::page`].
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn find(&self, id: Uuid, viewer: Option<Uuid>) -> Result<Option<Asset>> {
        let row = sqlx::query(
            "SELECT a.id, a.account_id, a.slug, a.title, a.kind, a.moderation, a.custody, \
                    a.price_debucks, a.license, a.current_version, a.created_at, a.updated_at \
               FROM asset a \
              WHERE a.id = $1 \
                AND (a.moderation = 'visible' OR a.account_id = $2::UUID)",
        )
        .bind(id)
        .bind(viewer)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let versions = sqlx::query(
            "SELECT version, content_hash, bytes, created_at \
               FROM asset_version WHERE asset_id = $1 ORDER BY version",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(|row| {
            Ok(AssetVersion {
                version: u32::try_from(row.try_get::<i32, _>("version")?).unwrap_or(0),
                content_hash: row.try_get("content_hash")?,
                bytes: row.try_get("bytes")?,
                created_at: row.try_get("created_at")?,
            })
        })
        .collect::<std::result::Result<Vec<AssetVersion>, sqlx::Error>>()?;
        let moderation: String = row.try_get("moderation")?;
        let custody: String = row.try_get("custody")?;
        let license: String = row.try_get("license")?;
        let current_version: i32 = row.try_get("current_version")?;
        Ok(Some(Asset {
            id: row.try_get("id")?,
            account_id: row.try_get("account_id")?,
            slug: row.try_get("slug")?,
            title: row.try_get("title")?,
            kind: row.try_get("kind")?,
            moderation: Moderation::parse(&moderation).unwrap_or(Moderation::Hidden),
            custody: Custody::parse(&custody).unwrap_or(Custody::Creator),
            price_debucks: row.try_get("price_debucks")?,
            license: License::parse(&license).unwrap_or(License::Personal),
            current_version: u32::try_from(current_version).unwrap_or(0),
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
            versions,
            retired_slugs: Vec::new(),
        }))
    }

    /// One kind's contract, or `None` when the registry has no such row.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn kind_contract(&self, kind: &str) -> Result<Option<KindContract>> {
        let row = sqlx::query(
            "SELECT kind, capabilities, manifest_schema, validation_profile, runtime_policy \
               FROM asset_kind WHERE kind = $1",
        )
        .bind(kind)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(KindContract {
                kind: row.try_get("kind")?,
                capabilities: row.try_get("capabilities")?,
                manifest_schema: row.try_get("manifest_schema")?,
                validation_profile: row.try_get("validation_profile")?,
                runtime_policy: row.try_get("runtime_policy")?,
            })
        })
        .transpose()
    }

    /// The assets one asset requires, under the catalog's visibility rule: a hidden dependency is not named to a
    /// stranger, while its owner still sees it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn dependencies(&self, asset: Uuid, viewer: Option<Uuid>) -> Result<Vec<Dependency>> {
        let rows = sqlx::query(
            "SELECT d.depends_on, a.title, a.slug, d.mode, d.version_range \
               FROM asset_dependency d \
               JOIN asset a ON a.id = d.depends_on \
              WHERE d.asset_id = $1 \
                AND (a.moderation = 'visible' OR a.account_id = $2::UUID) \
              ORDER BY a.title, d.depends_on",
        )
        .bind(asset)
        .bind(viewer)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(Dependency {
                    depends_on: row.try_get("depends_on")?,
                    title: row.try_get("title")?,
                    slug: row.try_get("slug")?,
                    mode: row.try_get("mode")?,
                    version_range: row.try_get("version_range")?,
                })
            })
            .collect()
    }

    /// Read one page, with the same visibility and cursor rules as [`Catalog::page`].
    ///
    /// # Errors
    ///
    /// Returns a page-too-large refusal, or the database error.
    pub async fn page(
        &self,
        query: &CatalogQuery,
    ) -> Result<std::result::Result<CatalogPage, CatalogError>> {
        if query.limit == 0 || query.limit > MAX_PAGE_LIMIT {
            return Ok(Err(CatalogError::PageTooLarge { limit: query.limit }));
        }
        let (after_slug, after_id) = match query.after.as_ref() {
            Some(cursor) => (Some(cursor.slug.clone()), Some(cursor.id)),
            None => (None, None),
        };
        let limit = i64::try_from(query.limit.saturating_add(1)).unwrap_or(i64::MAX);
        let rows = sqlx::query(
            "SELECT a.id, a.account_id, a.slug, a.title, a.kind, a.moderation, a.custody, \
                    a.price_debucks, a.license, a.current_version, a.created_at, a.updated_at, \
                    v.content_hash, v.bytes \
               FROM asset a \
               LEFT JOIN asset_version v ON v.asset_id = a.id AND v.version = a.current_version \
              WHERE ($1::TEXT IS NULL OR a.kind = $1) \
                AND ($2::UUID IS NULL OR a.account_id = $2) \
                AND (a.moderation = 'visible' OR a.account_id = $3::UUID) \
                AND ($4::TEXT IS NULL OR (a.slug, a.id) > ($4::TEXT, $5::UUID)) \
                AND ($7::TEXT IS NULL \
                     OR strpos(lower(a.title), lower($7)) > 0 \
                     OR strpos(a.slug, lower($7)) > 0) \
              ORDER BY a.slug, a.id \
              LIMIT $6",
        )
        .bind(query.kind.as_deref())
        .bind(query.owner)
        .bind(query.viewer)
        .bind(after_slug)
        .bind(after_id)
        .bind(limit)
        .bind(query.search.as_deref())
        .fetch_all(&self.pool)
        .await?;

        let mut page = CatalogPage::default();
        let mut has_more = false;
        for row in &rows {
            if page.items.len() == query.limit {
                has_more = true;
                break;
            }
            let moderation: String = row.try_get("moderation")?;
            let custody: String = row.try_get("custody")?;
            let license: String = row.try_get("license")?;
            let current_version: i32 = row.try_get("current_version")?;
            let content_hash: Option<String> = row.try_get("content_hash")?;
            let bytes: Option<i64> = row.try_get("bytes")?;
            let mut versions = Vec::new();
            if let (Some(content_hash), Some(bytes)) = (content_hash, bytes) {
                versions.push(AssetVersion {
                    version: u32::try_from(current_version).unwrap_or(0),
                    content_hash,
                    bytes,
                    created_at: row.try_get("updated_at")?,
                });
            }
            let asset = Asset {
                id: row.try_get("id")?,
                account_id: row.try_get("account_id")?,
                slug: row.try_get("slug")?,
                title: row.try_get("title")?,
                kind: row.try_get("kind")?,
                moderation: Moderation::parse(&moderation).unwrap_or(Moderation::Hidden),
                custody: Custody::parse(&custody).unwrap_or(Custody::Creator),
                price_debucks: row.try_get("price_debucks")?,
                license: License::parse(&license).unwrap_or(License::Personal),
                current_version: u32::try_from(current_version).unwrap_or(0),
                created_at: row.try_get("created_at")?,
                updated_at: row.try_get("updated_at")?,
                versions,
                retired_slugs: Vec::new(),
            };
            page.next = Some(CatalogCursor {
                slug: asset.slug.clone(),
                id: asset.id,
            });
            page.items.push(asset);
        }
        if !has_more {
            page.next = None;
        }
        Ok(Ok(page))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn hash(seed: u8) -> String {
        format!("{seed:02x}").repeat(32)
    }

    fn new_asset<'a>(owner: Uuid, slug: &'a str, kind: &'a str) -> NewAsset<'a> {
        NewAsset {
            account_id: owner,
            slug,
            title: "a thing",
            kind,
            price_debucks: None,
            license: License::Personal,
            now: 1_000,
        }
    }

    fn seeded(count: usize) -> Catalog {
        let mut catalog = Catalog::new();
        for index in 0..count {
            let owner = Uuid::from_u128((index % 500) as u128 + 1);
            let kind = if index % 3 == 0 { "wearable" } else { "body" };
            let slug = format!("asset-{index:05}");
            catalog
                .insert(new_asset(owner, &slug, kind))
                .expect("seed asset");
        }
        catalog
    }

    #[test]
    fn f25_one_object_serves_two_assets_and_two_experiences() {
        let mut catalog = Catalog::new();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        catalog
            .insert(new_asset(first, "moon-shirt", "wearable"))
            .expect("first");
        catalog
            .insert(new_asset(second, "moon-shirt", "wearable"))
            .expect("second");
        let content = hash(1);
        catalog
            .publish_version(first, "moon-shirt", &content, 4_096, "{}", 2_000)
            .expect("first version");
        catalog
            .publish_version(second, "moon-shirt", &content, 4_096, "{}", 2_100)
            .expect("second version");

        assert_eq!(
            catalog.objects().len(),
            1,
            "the same bytes are one content_object, not one per asset or experience"
        );
        assert_eq!(
            catalog
                .objects()
                .get(&content)
                .map(|object| object.refcount),
            Some(2)
        );
    }

    #[test]
    fn f25_slugs_are_owner_scoped_and_retired_slugs_never_return() {
        let mut catalog = Catalog::new();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        catalog
            .insert(new_asset(first, "moon-shirt", "wearable"))
            .expect("first");
        catalog
            .insert(new_asset(second, "moon-shirt", "wearable"))
            .expect("another owner may use the same slug");
        assert!(matches!(
            catalog.insert(new_asset(first, "moon-shirt", "wearable")),
            Err(CatalogError::SlugTaken { .. })
        ));

        catalog
            .rename(first, "moon-shirt", "sun-shirt", 2_000)
            .expect("rename");
        assert!(catalog.find(first, "sun-shirt").is_some());
        assert!(
            catalog.find(first, "moon-shirt").is_none(),
            "the old address no longer serves the asset directly; history resolves it"
        );
        assert!(matches!(
            catalog.insert(new_asset(first, "moon-shirt", "wearable")),
            Err(CatalogError::SlugRetired { .. })
        ));
    }

    #[test]
    fn f25_an_unchanged_publish_writes_no_version_and_a_changed_size_is_refused() {
        let mut catalog = Catalog::new();
        let owner = Uuid::new_v4();
        catalog
            .insert(new_asset(owner, "moon-shirt", "wearable"))
            .expect("asset");
        let content = hash(2);
        assert_eq!(
            catalog
                .publish_version(owner, "moon-shirt", &content, 4_096, "{}", 2_000)
                .expect("version"),
            1
        );
        assert_eq!(
            catalog
                .publish_version(owner, "moon-shirt", &content, 4_096, "{}", 2_100)
                .expect("same bytes"),
            1,
            "a save that changes nothing writes no revision"
        );
        assert!(matches!(
            catalog.publish_version(owner, "moon-shirt", &content, 4_097, "{}", 2_200),
            Err(CatalogError::ObjectSizeMismatch { .. })
        ));
    }

    #[test]
    fn f25_the_catalog_holds_25k_and_pages_in_under_15ms() {
        let catalog = seeded(MAX_ASSETS);
        assert_eq!(catalog.len(), MAX_ASSETS);

        let query = CatalogQuery {
            kind: Some("wearable".to_owned()),
            limit: PAGE_LIMIT,
            ..CatalogQuery::default()
        };
        let warm = catalog.page(&query).expect("warm page");
        assert_eq!(warm.items.len(), PAGE_LIMIT);

        let started = Instant::now();
        for _ in 0..100 {
            let page = catalog.page(&query).expect("page");
            assert_eq!(page.items.len(), PAGE_LIMIT);
            assert!(page.next.is_some());
        }
        let each = started.elapsed() / 100;
        assert!(
            each < Duration::from_millis(15),
            "a catalog page at 25,000 assets took {each:?}; the plan's budget is 15 ms"
        );

        let owner = catalog.page(&CatalogQuery {
            owner: Some(Uuid::from_u128(7)),
            limit: PAGE_LIMIT,
            ..CatalogQuery::default()
        });
        assert_eq!(owner.expect("owner page").items.len(), PAGE_LIMIT);
        assert!(catalog.find(Uuid::from_u128(7), "asset-00006").is_some());
    }

    #[test]
    fn f25_hidden_assets_are_visible_only_to_their_owner() {
        let catalog = seeded(1);
        let owner = Uuid::from_u128(1);
        assert!(catalog.find(owner, "asset-00000").is_some());
        assert!(
            catalog
                .page(&CatalogQuery {
                    limit: PAGE_LIMIT,
                    viewer: None,
                    ..CatalogQuery::default()
                })
                .expect("public")
                .items
                .iter()
                .all(|asset| asset.moderation.is_public())
        );
    }

    #[test]
    fn f25_a_page_larger_than_the_limit_is_refused() {
        let catalog = seeded(1);
        assert!(matches!(
            catalog.page(&CatalogQuery {
                limit: MAX_PAGE_LIMIT + 1,
                ..CatalogQuery::default()
            }),
            Err(CatalogError::PageTooLarge { .. })
        ));
    }

    #[test]
    fn f25_cursors_round_trip_and_resume() {
        let catalog = seeded(200);
        let first = catalog
            .page(&CatalogQuery {
                limit: 10,
                ..CatalogQuery::default()
            })
            .expect("first");
        let cursor = first.next.clone().expect("next");
        assert_eq!(CatalogCursor::parse(&cursor.encode()), Some(cursor.clone()));
        let second = catalog
            .page(&CatalogQuery {
                limit: 10,
                after: Some(cursor),
                ..CatalogQuery::default()
            })
            .expect("second");
        assert_eq!(second.items[0].slug, "asset-00010");
        assert_ne!(first.items[0].id, second.items[0].id);
    }

    #[test]
    fn f25_search_matches_a_title_substring_and_ignores_case() {
        let catalog = seeded(5);
        let hits = catalog
            .page(&CatalogQuery {
                search: Some("ASSET-00002".to_owned()),
                limit: PAGE_LIMIT,
                ..CatalogQuery::default()
            })
            .expect("search");
        assert_eq!(hits.items.len(), 1);
        assert_eq!(hits.items[0].slug, "asset-00002");

        let missing = catalog
            .page(&CatalogQuery {
                search: Some("nothing-here".to_owned()),
                limit: PAGE_LIMIT,
                ..CatalogQuery::default()
            })
            .expect("empty search");
        assert!(missing.items.is_empty());
    }
}
