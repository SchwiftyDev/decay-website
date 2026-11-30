-- I7's creator rollback: a pointer write to a head that already exists.
--
-- A rollback is only a pointer move if the old head's *whole* record is still somewhere. `game_manifest_history` keeps the
-- hashes and the time, which is what retention needs - it can answer "do we still owe these bytes?" - but a head is more
-- than two hashes: the mirrors, the creator key's fingerprint, its signature and the build facts all travel with it, and a
-- rollback that guessed at them would publish a manifest nobody signed.
--
-- So the archive: one row per (game, manifest) holding the complete published record, written by a trigger on the head
-- table rather than by the publisher. A trigger because there are several ways a head moves today - the publish route, a
-- republish of the same hash, a revocation - and a rollback that worked for one of them and not the others would be the
-- kind of gap that shows up during an incident.
CREATE TABLE game_manifest_archive (
  game_id UUID NOT NULL REFERENCES game (id) ON DELETE CASCADE,
  manifest_hash TEXT NOT NULL CHECK (manifest_hash ~ '^[0-9a-f]{64}$'),
  document_hash TEXT NOT NULL CHECK (document_hash ~ '^[0-9a-f]{64}$'),
  previous_hash TEXT CHECK (previous_hash IS NULL OR previous_hash ~ '^[0-9a-f]{64}$'),
  mirrors TEXT[] NOT NULL,
  signer TEXT NOT NULL,
  signature TEXT NOT NULL,
  published_at BIGINT NOT NULL,
  host TEXT NOT NULL DEFAULT 'client',
  listing TEXT NOT NULL DEFAULT 'public',
  directory TEXT NOT NULL DEFAULT '',
  bundle_version INTEGER NOT NULL DEFAULT 0,
  object_count INTEGER NOT NULL DEFAULT 0,
  archived_at BIGINT NOT NULL DEFAULT 0,
  PRIMARY KEY (game_id, manifest_hash)
);

CREATE OR REPLACE FUNCTION game_manifest_archive_row()
RETURNS TRIGGER
LANGUAGE plpgsql AS $game_manifest_archive_row$
BEGIN
  INSERT INTO game_manifest_archive (game_id, manifest_hash, document_hash, previous_hash, mirrors, signer, signature,
                                     published_at, host, listing, directory, bundle_version, object_count)
       VALUES (NEW.game_id, NEW.manifest_hash, NEW.document_hash, NEW.previous_hash, NEW.mirrors, NEW.signer,
               NEW.signature, NEW.published_at, NEW.host, NEW.listing, NEW.directory, NEW.bundle_version,
               NEW.object_count)
  ON CONFLICT (game_id, manifest_hash) DO NOTHING;
  RETURN NEW;
END
$game_manifest_archive_row$;

DROP TRIGGER IF EXISTS game_manifest_archive_after ON game_manifest;
CREATE TRIGGER game_manifest_archive_after
  AFTER INSERT OR UPDATE ON game_manifest
  FOR EACH ROW EXECUTE FUNCTION game_manifest_archive_row();

-- The head that already exists when this migration lands, so a deployment that has published before can roll back once
-- without waiting for a second publish.
INSERT INTO game_manifest_archive (game_id, manifest_hash, document_hash, previous_hash, mirrors, signer, signature,
                                   published_at, host, listing, directory, bundle_version, object_count)
SELECT game_id, manifest_hash, document_hash, previous_hash, mirrors, signer, signature, published_at, host, listing,
       directory, bundle_version, object_count
  FROM game_manifest
ON CONFLICT (game_id, manifest_hash) DO NOTHING;

-- The pointer write. `p_expected` is the head the caller believes is current, which is the same compare-and-swap the
-- publish route uses: a rollback that silently overwrote somebody else's publish would be worse than a refusal.
--
-- The statuses are the sentences the route renders:
--   rolled-back  the head now names the previous record; `manifest` is its hash
--   conflict     the caller's expected head is not the head; `manifest` is the current one
--   no-head      the game has never published
--   no-previous  the current head replaced nothing, so there is nothing to go back to
--   no-facts     the previous head's record is not in the archive, which means it was published before 0029
CREATE OR REPLACE FUNCTION game_manifest_rollback(
  p_game UUID,
  p_expected TEXT,
  p_now BIGINT
) RETURNS TABLE (status TEXT, manifest TEXT)
LANGUAGE plpgsql AS $game_manifest_rollback$
DECLARE
  current_head game_manifest%ROWTYPE;
  previous_head game_manifest_archive%ROWTYPE;
BEGIN
  SELECT * INTO current_head FROM game_manifest WHERE game_id = p_game FOR UPDATE;
  IF NOT FOUND THEN
    RETURN QUERY SELECT 'no-head'::TEXT, NULL::TEXT;
    RETURN;
  END IF;
  IF current_head.manifest_hash <> p_expected THEN
    RETURN QUERY SELECT 'conflict'::TEXT, current_head.manifest_hash;
    RETURN;
  END IF;
  IF current_head.previous_hash IS NULL THEN
    RETURN QUERY SELECT 'no-previous'::TEXT, NULL::TEXT;
    RETURN;
  END IF;

  SELECT * INTO previous_head
    FROM game_manifest_archive
   WHERE game_id = p_game AND manifest_hash = current_head.previous_hash;
  IF NOT FOUND THEN
    RETURN QUERY SELECT 'no-facts'::TEXT, NULL::TEXT;
    RETURN;
  END IF;

  UPDATE game_manifest
     SET manifest_hash  = previous_head.manifest_hash,
         document_hash  = previous_head.document_hash,
         previous_hash  = previous_head.previous_hash,
         mirrors        = previous_head.mirrors,
         signer         = previous_head.signer,
         signature      = previous_head.signature,
         published_at   = p_now,
         host           = previous_head.host,
         listing        = previous_head.listing,
         directory      = previous_head.directory,
         bundle_version = previous_head.bundle_version,
         object_count   = previous_head.object_count
   WHERE game_id = p_game;

  -- The history is append-only and is what retention reads, so the rollback is a head move like any other: the record it
  -- left is appended, which keeps the bytes the launcher may still ask for accounted for.
  INSERT INTO game_manifest_history (game_id, manifest_hash, document_hash, published_at)
       VALUES (p_game, previous_head.manifest_hash, previous_head.document_hash, p_now);

  RETURN QUERY SELECT 'rolled-back'::TEXT, previous_head.manifest_hash;
END
$game_manifest_rollback$;
