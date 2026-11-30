-- The head a launcher reads, with the three facts an installer needs before it fetches a byte.
--
-- `game_manifest` recorded where the bytes are. A launcher also has to know which build it is getting (so "install the
-- same version again" is a no-op rather than a second copy), how many objects the head names (so progress is a fraction
-- of a real count rather than a guess), and whether the head was withdrawn (so a revoked bundle is refused by name
-- instead of by a missing object).
--
-- The values are written by `POST /v1/publish/manifest` from the manifest object the site reads back at commit, which is
-- why they are not nullable: a head always has a count, and a manifest the site could not read never becomes a head.
-- `revoked_at` is the one nullable column, because most heads are not revoked.

ALTER TABLE game_manifest ADD COLUMN bundle_version INTEGER NOT NULL DEFAULT 0;
ALTER TABLE game_manifest ADD COLUMN object_count  INTEGER NOT NULL DEFAULT 0;
ALTER TABLE game_manifest ADD COLUMN revoked_at    BIGINT;

COMMENT ON COLUMN game_manifest.bundle_version IS
  'The bundleVersion the cooked manifest declares; what a launcher compares to decide an install is already current.';
COMMENT ON COLUMN game_manifest.object_count IS
  'How many objects the manifest entry table names; what an install reports progress against (I3).';
COMMENT ON COLUMN game_manifest.revoked_at IS
  'When the head was withdrawn (D20/I7). A revoked head is still readable for rollback and refused by installers.';
