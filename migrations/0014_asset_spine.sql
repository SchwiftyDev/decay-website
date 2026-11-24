-- D1: the asset spine.
--
-- Before this migration, identical bytes were duplicated per experience: a shirt worn by two games was two storage
-- rows and two charges. `content_object` is the one row per hash that fixes that, and `asset_version` points at it.
-- An asset is owned by one account and addressed by a slug that is unique inside that account, not globally: two
-- creators may both have a `moon` shirt, and neither can take the other's address.
--
-- `asset_kind` and `wear_channel` are registries with no rows. They are tables rather than Rust enums because the
-- cooker (D5) and Insert (D10b) add rows without a deploy, and because a kind that exists at 1.0 is a permanent
-- contract. This migration deliberately inserts nothing into them: the first rows are the cooker's, and a seeded
-- kind would be a contract nobody authored.
--
-- `experience.asset_id` is nullable: an experience published before this migration has no asset yet, and the
-- compatibility view keeps the publish path reading the same columns while the link is filled in.

CREATE TABLE asset_kind (
  kind TEXT PRIMARY KEY CHECK (char_length(kind) BETWEEN 1 AND 64),
  capabilities TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
  manifest_schema TEXT NOT NULL CHECK (char_length(manifest_schema) BETWEEN 1 AND 512),
  validation_profile TEXT NOT NULL CHECK (char_length(validation_profile) BETWEEN 1 AND 128),
  runtime_policy TEXT NOT NULL CHECK (char_length(runtime_policy) BETWEEN 1 AND 128),
  created_at BIGINT NOT NULL
);

CREATE TABLE wear_channel (
  channel TEXT PRIMARY KEY CHECK (char_length(channel) BETWEEN 1 AND 64),
  body_layer TEXT NOT NULL CHECK (body_layer IN ('base', 'outer', 'accessory', 'hair')),
  sort_order INTEGER NOT NULL CHECK (sort_order >= 0),
  max_pieces INTEGER NOT NULL DEFAULT 1 CHECK (max_pieces >= 1),
  created_at BIGINT NOT NULL
);

-- One row per distinct byte sequence, whatever names it. `refcount` is how many asset versions name it, so the
-- second game to wear a shirt adds a reference rather than a copy. `reclaim_after` is the same seven day window
-- the storage ledger uses: a mistaken delete is recoverable, and the row only disappears when the window closes.
CREATE TABLE content_object (
  hash TEXT PRIMARY KEY CHECK (hash ~ '^[0-9a-f]{64}$'),
  bytes BIGINT NOT NULL CHECK (bytes > 0 AND bytes <= 4194304),
  refcount INTEGER NOT NULL DEFAULT 1 CHECK (refcount >= 0),
  committed_at BIGINT NOT NULL,
  reclaim_after BIGINT
);

CREATE INDEX content_object_reclaim_idx ON content_object (reclaim_after) WHERE reclaim_after IS NOT NULL;

CREATE TABLE asset (
  id UUID PRIMARY KEY,
  account_id UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  slug TEXT NOT NULL CHECK (slug ~ '^[a-z0-9][a-z0-9_-]{2,31}$'),
  title TEXT NOT NULL CHECK (char_length(title) BETWEEN 1 AND 80),
  kind TEXT NOT NULL REFERENCES asset_kind (kind),
  moderation TEXT NOT NULL DEFAULT 'visible' CHECK (moderation IN ('visible', 'hidden', 'removed')),
  custody TEXT NOT NULL DEFAULT 'creator' CHECK (custody IN ('creator', 'platform')),
  price_debucks BIGINT CHECK (price_debucks IS NULL OR price_debucks >= 0),
  license TEXT NOT NULL DEFAULT 'personal' CHECK (license IN ('personal', 'commercial', 'creative_commons')),
  current_version INTEGER NOT NULL DEFAULT 0 CHECK (current_version >= 0),
  created_at BIGINT NOT NULL,
  updated_at BIGINT NOT NULL,
  UNIQUE (account_id, slug),
  CHECK (custody = 'creator' OR moderation <> 'removed')
);

CREATE INDEX asset_kind_visible_idx ON asset (kind, slug) WHERE moderation = 'visible';
CREATE INDEX asset_account_idx ON asset (account_id, slug);

-- One immutable version. `current_version` on the asset is the pointer, so a reader never has to sort to find the
-- latest, and an old version stays readable after a new one lands. `manifest` is the authored metadata the cooker
-- and Insert write; it is not the bytes.
CREATE TABLE asset_version (
  asset_id UUID NOT NULL REFERENCES asset (id) ON DELETE CASCADE,
  version INTEGER NOT NULL CHECK (version >= 1),
  content_hash TEXT NOT NULL REFERENCES content_object (hash),
  bytes BIGINT NOT NULL CHECK (bytes > 0 AND bytes <= 4194304),
  manifest JSONB NOT NULL DEFAULT '{}'::JSONB,
  created_at BIGINT NOT NULL,
  PRIMARY KEY (asset_id, version)
);

-- A retired slug keeps redirecting to the asset that used to hold it, and stops the same owner from minting it a
-- second time for a different asset. Rows are never deleted: a move that happened must keep resolving.
CREATE TABLE asset_slug_history (
  account_id UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  slug TEXT NOT NULL CHECK (slug ~ '^[a-z0-9][a-z0-9_-]{2,31}$'),
  asset_id UUID NOT NULL REFERENCES asset (id) ON DELETE CASCADE,
  retired_at BIGINT NOT NULL,
  PRIMARY KEY (account_id, slug)
);

-- A linked dependency follows the other asset's versions; a fork pins its bytes and stops following. The range is
-- text because the version policy belongs to the kind registry, not to Postgres.
CREATE TABLE asset_dependency (
  asset_id UUID NOT NULL REFERENCES asset (id) ON DELETE CASCADE,
  depends_on UUID NOT NULL REFERENCES asset (id) ON DELETE CASCADE,
  mode TEXT NOT NULL CHECK (mode IN ('linked', 'fork')),
  version_range TEXT NOT NULL CHECK (char_length(version_range) BETWEEN 1 AND 64),
  created_at BIGINT NOT NULL,
  PRIMARY KEY (asset_id, depends_on),
  CHECK (asset_id <> depends_on)
);

CREATE INDEX asset_dependency_reverse_idx ON asset_dependency (depends_on);

-- The experience's avatar or asset document may be an asset later; publishing before this column existed must keep
-- working, so it is nullable and the view below is what the publish path reads.
ALTER TABLE experience ADD COLUMN asset_id UUID REFERENCES asset (id) ON DELETE SET NULL;

CREATE VIEW experience_published AS
  SELECT id, account_id, handle, moderation, created_at, published_at, asset_id
    FROM experience;

-- Link one content object, or add a reference to the existing row. Two different byte counts under one hash is a
-- caller bug, not a refcount: charging the larger one would hide it.
CREATE FUNCTION content_object_link(p_hash TEXT, p_bytes BIGINT, p_now BIGINT)
RETURNS TEXT
LANGUAGE plpgsql AS $content_object_link$
DECLARE
  existing BIGINT;
  live     INTEGER;
BEGIN
  IF p_hash !~ '^[0-9a-f]{64}$' THEN
    RETURN 'bad-hash';
  END IF;
  IF p_bytes <= 0 OR p_bytes > 4194304 THEN
    RETURN 'object-too-large';
  END IF;

  SELECT bytes, refcount INTO existing, live FROM content_object WHERE hash = p_hash FOR UPDATE;
  IF existing IS NOT NULL AND existing <> p_bytes THEN
    RETURN 'size-mismatch';
  END IF;
  IF existing IS NOT NULL AND live <= 0 THEN
    UPDATE content_object
       SET refcount = 1, reclaim_after = NULL
     WHERE hash = p_hash;
    RETURN 'reclaimed';
  END IF;

  INSERT INTO content_object (hash, bytes, refcount, committed_at)
       VALUES (p_hash, p_bytes, 1, p_now)
  ON CONFLICT (hash) DO UPDATE
     SET refcount = content_object.refcount + 1,
         reclaim_after = NULL;
  RETURN 'linked';
END
$content_object_link$;

-- Drop one reference. A row that reaches zero becomes reclaimable; a row already at zero is left alone, because a
-- second unpublish must not extend the window.
CREATE FUNCTION content_object_unlink(p_hash TEXT, p_now BIGINT)
RETURNS INTEGER
LANGUAGE plpgsql AS $content_object_unlink$
DECLARE
  remaining INTEGER;
BEGIN
  UPDATE content_object
     SET refcount = GREATEST(refcount - 1, 0),
         reclaim_after = CASE WHEN refcount <= 1 THEN p_now + 604800 ELSE reclaim_after END
   WHERE hash = p_hash
  RETURNING refcount INTO remaining;
  RETURN COALESCE(remaining, 0);
END
$content_object_unlink$;

-- Rename an asset inside its owner. The old slug becomes history and can never be taken again by this owner; the
-- asset that held it keeps resolving. Any other owner may still use that slug, which is what owner-scoped means.
CREATE FUNCTION asset_rename(p_asset UUID, p_slug TEXT, p_now BIGINT)
RETURNS TEXT
LANGUAGE plpgsql AS $asset_rename$
DECLARE
  owner   UUID;
  current TEXT;
BEGIN
  SELECT account_id, slug INTO owner, current FROM asset WHERE id = p_asset FOR UPDATE;
  IF NOT FOUND THEN
    RETURN 'no-asset';
  END IF;
  IF current = p_slug THEN
    RETURN 'unchanged';
  END IF;
  IF p_slug !~ '^[a-z0-9][a-z0-9_-]{2,31}$' THEN
    RETURN 'bad-slug';
  END IF;
  IF EXISTS (SELECT 1 FROM asset WHERE account_id = owner AND slug = p_slug) THEN
    RETURN 'slug-taken';
  END IF;
  IF EXISTS (SELECT 1 FROM asset_slug_history WHERE account_id = owner AND slug = p_slug) THEN
    RETURN 'slug-retired';
  END IF;

  INSERT INTO asset_slug_history (account_id, slug, asset_id, retired_at)
       VALUES (owner, current, p_asset, p_now);
  UPDATE asset SET slug = p_slug, updated_at = p_now WHERE id = p_asset;
  RETURN 'renamed';
END
$asset_rename$;
