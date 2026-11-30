-- The storage ledger, recompiled against the names the schema actually has.
--
-- Migration 0024 renamed `experience` to `game`, `experience_id` to `game_id` and `experience_manifest_history` to
-- `game_manifest_history`. Postgres rewrites a view's query when its table is renamed and rewrites a function's
-- *signature* when a type is renamed, but a PL/pgSQL body is text: it is parsed when the function is first called, so
-- every ledger function kept saying `experience` and failed the first time a reservation was taken.
--
-- Measured before this migration: `POST /v1/upload/reserve` answered 503 with `relation "experience" does not exist`,
-- and `storage_sweep` named a history table that no longer exists, so the collector could not see the manifests it is
-- supposed to protect. `POST /v1/publish/manifest` would have failed the same way at `storage_commit`.
--
-- The parameter names stay exactly as 0003 wrote them (`p_experience`), because `CREATE OR REPLACE FUNCTION` refuses to
-- rename an input parameter and a drop-and-create would take the function's identity with it. Only the bodies change,
-- and they change nothing but the names: same arithmetic, same statuses, same locks.
--
-- One status also changes, and it is a fix rather than a rename: the function answered `experience-full` where the Rust
-- reader has always matched `game-full` (`data/storage.rs`, `Refusal::GameFull`), so a full game reached the route's
-- "the database answered something unknown" arm instead of the refusal with the numbers in it.

CREATE OR REPLACE FUNCTION storage_account_limit(p_account UUID, p_now BIGINT)
RETURNS BIGINT
LANGUAGE plpgsql AS $storage_account_limit$
DECLARE
  lifted_limit BIGINT := 67108864;
  ramp_limit   BIGINT := 16777216;
  created      BIGINT;
BEGIN
  IF EXISTS (
    SELECT 1
      FROM game
     WHERE account_id = p_account
       AND published_at IS NOT NULL
       AND moderation = 'visible'
  ) THEN
    RETURN lifted_limit;
  END IF;

  SELECT created_at INTO created FROM account WHERE id = p_account;
  IF created IS NOT NULL AND created + 604800 <= p_now THEN
    RETURN lifted_limit;
  END IF;
  RETURN ramp_limit;
END
$storage_account_limit$;

CREATE OR REPLACE FUNCTION storage_reserve(
  p_account UUID,
  p_experience UUID,
  p_hash TEXT,
  p_bytes BIGINT,
  p_object_limit BIGINT,
  p_experience_limit BIGINT,
  p_max_objects BIGINT,
  p_global_cap BIGINT,
  p_window BIGINT,
  p_now BIGINT
) RETURNS TABLE (status TEXT, reservation UUID)
LANGUAGE plpgsql AS $storage_reserve$
DECLARE
  account_limit BIGINT;
  account_used  BIGINT;
  account_hold  BIGINT;
  xp_used       BIGINT;
  xp_hold       BIGINT;
  object_count  BIGINT;
  admitted      TEXT;
  claimed       UUID;
BEGIN
  PERFORM 1 FROM account WHERE id = p_account FOR UPDATE;
  IF NOT FOUND THEN
    RETURN QUERY SELECT 'no-account'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM game WHERE id = p_experience AND account_id = p_account
  ) THEN
    RETURN QUERY SELECT 'no-game'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  IF p_bytes <= 0 OR p_bytes > p_object_limit THEN
    RETURN QUERY SELECT 'object-too-large'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  IF EXISTS (
    SELECT 1 FROM storage_object
     WHERE game_id = p_experience AND hash = p_hash AND refcount > 0
  ) THEN
    RETURN QUERY SELECT 'present'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  SELECT COALESCE(SUM(bytes), 0) INTO xp_used
    FROM storage_object WHERE game_id = p_experience;
  SELECT COALESCE(SUM(bytes), 0) INTO xp_hold
    FROM storage_reservation
   WHERE game_id = p_experience AND committed_at IS NULL AND released_at IS NULL;
  SELECT COUNT(*) INTO object_count
    FROM storage_object WHERE game_id = p_experience;

  IF object_count >= p_max_objects THEN
    RETURN QUERY SELECT 'too-many-objects'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  IF xp_used + xp_hold + p_bytes > p_experience_limit THEN
    RETURN QUERY SELECT 'game-full'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  account_limit := storage_account_limit(p_account, p_now);
  SELECT COALESCE(SUM(o.bytes), 0) INTO account_used
    FROM storage_object o
    JOIN game e ON e.id = o.game_id
   WHERE e.account_id = p_account;
  SELECT COALESCE(SUM(r.bytes), 0) INTO account_hold
    FROM storage_reservation r
   WHERE r.account_id = p_account AND r.committed_at IS NULL AND r.released_at IS NULL;

  IF account_used + account_hold + p_bytes > account_limit THEN
    RETURN QUERY SELECT 'account-full'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  admitted := budget_admit('r2_storage_bytes', p_bytes, p_global_cap, p_window, p_now);
  IF admitted <> 'admitted' THEN
    RETURN QUERY SELECT 'platform-full'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  INSERT INTO storage_reservation (id, account_id, game_id, hash, bytes, window_start, created_at)
       VALUES (gen_random_uuid(), p_account, p_experience, p_hash, p_bytes, p_window, p_now)
    RETURNING id INTO claimed;

  RETURN QUERY SELECT 'reserved'::TEXT, claimed;
END
$storage_reserve$;

CREATE OR REPLACE FUNCTION storage_commit(p_reservation UUID, p_now BIGINT)
RETURNS TEXT
LANGUAGE plpgsql AS $storage_commit$
DECLARE
  claim       storage_reservation;
  existing    BIGINT;
BEGIN
  SELECT * INTO claim FROM storage_reservation WHERE id = p_reservation FOR UPDATE;
  IF NOT FOUND THEN
    RETURN 'no-reservation';
  END IF;
  IF claim.committed_at IS NOT NULL THEN
    RETURN 'already-committed';
  END IF;
  IF claim.released_at IS NOT NULL THEN
    RETURN 'released';
  END IF;

  SELECT bytes INTO existing
    FROM storage_object
   WHERE game_id = claim.game_id AND hash = claim.hash;
  IF existing IS NOT NULL AND existing <> claim.bytes THEN
    RETURN 'size-mismatch';
  END IF;

  INSERT INTO storage_object (game_id, hash, bytes, refcount, committed_at)
       VALUES (claim.game_id, claim.hash, claim.bytes, 1, p_now)
  ON CONFLICT (game_id, hash) DO UPDATE
     SET refcount     = storage_object.refcount + 1,
         reclaim_after = NULL;

  UPDATE storage_reservation SET committed_at = p_now WHERE id = p_reservation;
  PERFORM budget_settle('r2_storage_bytes', claim.bytes, claim.window_start);
  RETURN 'committed';
END
$storage_commit$;

CREATE OR REPLACE FUNCTION storage_release(p_reservation UUID, p_now BIGINT)
RETURNS TEXT
LANGUAGE plpgsql AS $storage_release$
DECLARE
  claim storage_reservation;
BEGIN
  SELECT * INTO claim FROM storage_reservation WHERE id = p_reservation FOR UPDATE;
  IF NOT FOUND THEN
    RETURN 'no-reservation';
  END IF;
  IF claim.committed_at IS NOT NULL THEN
    RETURN 'already-committed';
  END IF;
  IF claim.released_at IS NOT NULL THEN
    RETURN 'released';
  END IF;

  UPDATE storage_reservation SET released_at = p_now WHERE id = p_reservation;
  PERFORM budget_release('r2_storage_bytes', claim.bytes, claim.window_start);
  RETURN 'released';
END
$storage_release$;

CREATE OR REPLACE FUNCTION storage_retire(p_experience UUID, p_now BIGINT)
RETURNS BIGINT
LANGUAGE plpgsql AS $storage_retire$
DECLARE
  retired BIGINT;
BEGIN
  WITH changed AS (
    UPDATE storage_object
       SET refcount      = GREATEST(refcount - 1, 0),
           reclaim_after = CASE WHEN refcount <= 1 THEN p_now + 604800 ELSE reclaim_after END
     WHERE game_id = p_experience
    RETURNING 1
  )
  SELECT COUNT(*) INTO retired FROM changed;
  RETURN retired;
END
$storage_retire$;

CREATE OR REPLACE FUNCTION storage_sweep(p_now BIGINT)
RETURNS BIGINT
LANGUAGE plpgsql AS $storage_sweep$
DECLARE
  removed BIGINT;
BEGIN
  WITH gone AS (
    DELETE FROM storage_object o
     WHERE o.refcount <= 0
       AND o.reclaim_after IS NOT NULL
       AND o.reclaim_after <= p_now
       AND NOT EXISTS (
             SELECT 1 FROM game_manifest_history h
              WHERE h.manifest_hash = o.hash OR h.document_hash = o.hash
           )
    RETURNING 1
  )
  SELECT COUNT(*) INTO removed FROM gone;
  RETURN removed;
END
$storage_sweep$;

COMMENT ON FUNCTION storage_sweep(BIGINT) IS
  'Collects unreferenced storage objects, except a hash a published manifest history still names (R-MANIFEST-PUBLISH).';

-- A full game is a refusal with its numbers in it, not an unknown answer from the database.
COMMENT ON FUNCTION storage_reserve(UUID, UUID, TEXT, BIGINT, BIGINT, BIGINT, BIGINT, BIGINT, BIGINT, BIGINT) IS
  'Claims bytes before they are written (D8); refuses with a named status, never with an exception.';
