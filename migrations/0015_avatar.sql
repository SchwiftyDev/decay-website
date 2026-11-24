-- D3: the saved look.
--
-- An appearance is content, not a person. The canonical bytes of a look live once in `avatar_look`, keyed by their
-- BLAKE3 hash; an account holds an 8-byte pointer in `avatar` and five more in `avatar_revision`. Two accounts
-- wearing the same outfit therefore share one row, one poster and one preview bundle, and the engine's `fixed` look
-- source can resolve a hash with no account at all.
--
-- `avatar_look.bytes` is TEXT rather than JSONB on purpose: JSONB reorders keys, and the hash is over the exact
-- canonical byte sequence. The web is the only producer of those bytes for a saved look (plan §8.1).
--
-- A look is reclaimed the same way a content object is: when the last reference goes away it becomes reclaimable
-- after seven days, and the sweep deletes it only when nothing at all names it. The reference sources are an active
-- pointer, a retained revision, a preset, and a published experience's pinned look. The experience pin is the column
-- this migration adds to `experience`: `Character.look = "fixed"` (D4) writes it, and it is why deleting the account
-- that first authored a popular look does not break the game wearing it.
--
-- The touch function keeps `reclaim_after` honest under every path, including the account erase that cascades three
-- tables in one statement. It runs from row triggers, so no caller has to remember to release a look.

CREATE TABLE avatar_look (
  hash TEXT PRIMARY KEY CHECK (hash ~ '^[0-9a-f]{64}$'),
  bytes TEXT NOT NULL CHECK (char_length(bytes) BETWEEN 2 AND 2048),
  created_at BIGINT NOT NULL,
  reclaim_after BIGINT
);

CREATE INDEX avatar_look_reclaim_idx ON avatar_look (reclaim_after) WHERE reclaim_after IS NOT NULL;

CREATE TABLE avatar (
  account_id UUID PRIMARY KEY REFERENCES account (id) ON DELETE CASCADE,
  look_hash TEXT NOT NULL REFERENCES avatar_look (hash),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  updated_at BIGINT NOT NULL
);

CREATE INDEX avatar_look_idx ON avatar (look_hash);

CREATE TABLE avatar_revision (
  account_id UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  revision INTEGER NOT NULL CHECK (revision >= 1),
  look_hash TEXT NOT NULL REFERENCES avatar_look (hash),
  created_at BIGINT NOT NULL,
  PRIMARY KEY (account_id, revision)
);

CREATE INDEX avatar_revision_look_idx ON avatar_revision (look_hash);

CREATE TABLE avatar_preset (
  id UUID PRIMARY KEY,
  account_id UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 32),
  look_hash TEXT NOT NULL REFERENCES avatar_look (hash),
  visibility TEXT NOT NULL CHECK (visibility IN ('private', 'unlisted', 'public')),
  created_at BIGINT NOT NULL,
  UNIQUE (account_id, name)
);

CREATE INDEX avatar_preset_look_idx ON avatar_preset (look_hash);

-- The pin source for a look no account owns. Nullable because every experience published before this migration has
-- no pinned look; D4 is what starts writing it.
ALTER TABLE experience ADD COLUMN look_hash TEXT REFERENCES avatar_look (hash);

CREATE INDEX experience_look_idx ON experience (look_hash) WHERE look_hash IS NOT NULL;

-- Reference count across all four sources. A zero is the only state in which the seven day window may start, so a
-- look someone is still wearing is never even scheduled for deletion.
CREATE FUNCTION avatar_look_references(p_hash TEXT)
RETURNS BIGINT
LANGUAGE sql STABLE AS $avatar_look_references$
  SELECT (SELECT count(*) FROM avatar WHERE look_hash = p_hash)
       + (SELECT count(*) FROM avatar_revision WHERE look_hash = p_hash)
       + (SELECT count(*) FROM avatar_preset WHERE look_hash = p_hash)
       + (SELECT count(*) FROM experience WHERE look_hash = p_hash)
$avatar_look_references$;

CREATE FUNCTION avatar_look_touch(p_hash TEXT, p_now BIGINT)
RETURNS VOID
LANGUAGE plpgsql AS $avatar_look_touch$
BEGIN
  IF avatar_look_references(p_hash) = 0 THEN
    UPDATE avatar_look
       SET reclaim_after = p_now + 604800
     WHERE hash = p_hash AND reclaim_after IS NULL;
  ELSE
    UPDATE avatar_look
       SET reclaim_after = NULL
     WHERE hash = p_hash AND reclaim_after IS NOT NULL;
  END IF;
END
$avatar_look_touch$;

-- One trigger function for the three reference tables. `RETURN NULL` because these are AFTER triggers and none of
-- them rewrites the row it fired for.
CREATE FUNCTION avatar_reference_changed()
RETURNS TRIGGER
LANGUAGE plpgsql AS $avatar_reference_changed$
DECLARE
  changed_at BIGINT := (EXTRACT(EPOCH FROM clock_timestamp()))::BIGINT;
BEGIN
  IF TG_OP = 'INSERT' THEN
    PERFORM avatar_look_touch(NEW.look_hash, changed_at);
  ELSIF TG_OP = 'DELETE' THEN
    PERFORM avatar_look_touch(OLD.look_hash, changed_at);
  ELSE
    PERFORM avatar_look_touch(OLD.look_hash, changed_at);
    IF NEW.look_hash <> OLD.look_hash THEN
      PERFORM avatar_look_touch(NEW.look_hash, changed_at);
    END IF;
  END IF;
  RETURN NULL;
END
$avatar_reference_changed$;

CREATE TRIGGER avatar_reference_changed
  AFTER INSERT OR UPDATE OR DELETE ON avatar
  FOR EACH ROW EXECUTE FUNCTION avatar_reference_changed();

CREATE TRIGGER avatar_revision_reference_changed
  AFTER INSERT OR UPDATE OR DELETE ON avatar_revision
  FOR EACH ROW EXECUTE FUNCTION avatar_reference_changed();

CREATE TRIGGER avatar_preset_reference_changed
  AFTER INSERT OR UPDATE OR DELETE ON avatar_preset
  FOR EACH ROW EXECUTE FUNCTION avatar_reference_changed();

-- Delete only looks whose window has closed and that nothing names. The `NOT EXISTS` arms repeat the reference
-- function's work deliberately: a trigger that failed to run must not turn into a deleted look someone is wearing.
CREATE FUNCTION avatar_look_sweep(p_now BIGINT)
RETURNS BIGINT
LANGUAGE plpgsql AS $avatar_look_sweep$
DECLARE
  removed BIGINT;
BEGIN
  WITH gone AS (
    DELETE FROM avatar_look l
     WHERE l.reclaim_after IS NOT NULL
       AND l.reclaim_after <= p_now
       AND NOT EXISTS (SELECT 1 FROM avatar a WHERE a.look_hash = l.hash)
       AND NOT EXISTS (SELECT 1 FROM avatar_revision r WHERE r.look_hash = l.hash)
       AND NOT EXISTS (SELECT 1 FROM avatar_preset p WHERE p.look_hash = l.hash)
       AND NOT EXISTS (SELECT 1 FROM experience e WHERE e.look_hash = l.hash)
    RETURNING 1
  )
  SELECT count(*) INTO removed FROM gone;
  RETURN removed;
END
$avatar_look_sweep$;
