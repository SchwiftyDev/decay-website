-- A7: the storage ledger.
--
-- Storage is reservation-before-bytes (D8): a publish claims the bytes it is about to write, and a write
-- that cannot claim them never opens a socket. The platform holds documents and covers only - creator assets
-- are references the creator hosts (D39) - so the largest thing this can be asked to keep is a few megabytes
-- of text, and the 64 MiB account ceiling bounds abuse rather than ambition.
--
-- The numbers live in Rust (`data::storage::Limits`) so a lane can test the arithmetic without a database.
-- The functions below take them as arguments and do the one thing Rust cannot: check and write under a row
-- lock, in the same transaction that claims the global budget line.

CREATE TABLE experience (
  id UUID PRIMARY KEY,
  account_id UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  handle TEXT NOT NULL CHECK (handle ~ '^[a-z0-9][a-z0-9_-]{2,31}$'),
  moderation TEXT NOT NULL DEFAULT 'visible' CHECK (moderation IN ('visible', 'hidden', 'removed')),
  created_at BIGINT NOT NULL,
  published_at BIGINT
);

CREATE INDEX experience_account_idx ON experience (account_id);
CREATE UNIQUE INDEX experience_live_handle_idx ON experience (handle) WHERE moderation <> 'removed';

-- One stored object, keyed by its hash. `refcount` is how many documents name it, which is what makes an
-- unchanged republish cost zero bytes instead of a second copy. A retired object keeps its row until the
-- reclaimable window closes, so a mistaken delete is recoverable inside seven days (A7).
CREATE TABLE storage_object (
  experience_id UUID NOT NULL REFERENCES experience (id) ON DELETE CASCADE,
  hash TEXT NOT NULL CHECK (hash ~ '^[0-9a-f]{64}$'),
  bytes BIGINT NOT NULL CHECK (bytes > 0 AND bytes <= 4194304),
  refcount INTEGER NOT NULL DEFAULT 1 CHECK (refcount >= 0),
  committed_at BIGINT NOT NULL,
  reclaim_after BIGINT,
  PRIMARY KEY (experience_id, hash)
);

CREATE INDEX storage_object_reclaim_idx ON storage_object (reclaim_after) WHERE reclaim_after IS NOT NULL;

-- One claim, one row. `committed_at` and `released_at` are the two endings; a row with neither is live and
-- counts against both ceilings, which is what keeps a crash from releasing a limit it never spent.
CREATE TABLE storage_reservation (
  id UUID PRIMARY KEY,
  account_id UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  experience_id UUID NOT NULL REFERENCES experience (id) ON DELETE CASCADE,
  hash TEXT NOT NULL CHECK (hash ~ '^[0-9a-f]{64}$'),
  bytes BIGINT NOT NULL CHECK (bytes > 0),
  window_start BIGINT NOT NULL,
  created_at BIGINT NOT NULL,
  committed_at BIGINT,
  released_at BIGINT
);

CREATE INDEX storage_reservation_open_idx ON storage_reservation (account_id) WHERE committed_at IS NULL AND released_at IS NULL;

-- The ceiling for one account, in bytes: 16 MiB until its first moderated publish or seven days, then 64 MiB.
-- Both halves are D8's, and the ramp is why 512 fresh accounts cannot take the platform from zero to 8 GB.
CREATE FUNCTION storage_account_limit(p_account UUID, p_now BIGINT)
RETURNS BIGINT
LANGUAGE plpgsql AS $storage_account_limit$
DECLARE
  lifted_limit BIGINT := 67108864;
  ramp_limit   BIGINT := 16777216;
  created      BIGINT;
BEGIN
  IF EXISTS (
    SELECT 1
      FROM experience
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

-- Claim the bytes for one object, or refuse and write nothing.
--
-- The account row is locked first: two uploads from the same account serialise there, so neither can see room
-- the other is about to take. The global line is claimed through `budget_admit` in the same transaction, which
-- is the D44 rule - a reservation is a write, so it goes through the one gate.
CREATE FUNCTION storage_reserve(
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
    SELECT 1 FROM experience WHERE id = p_experience AND account_id = p_account
  ) THEN
    RETURN QUERY SELECT 'no-experience'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  IF p_bytes <= 0 OR p_bytes > p_object_limit THEN
    RETURN QUERY SELECT 'object-too-large'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  IF EXISTS (
    SELECT 1 FROM storage_object
     WHERE experience_id = p_experience AND hash = p_hash AND refcount > 0
  ) THEN
    RETURN QUERY SELECT 'present'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  SELECT COALESCE(SUM(bytes), 0) INTO xp_used
    FROM storage_object WHERE experience_id = p_experience;
  SELECT COALESCE(SUM(bytes), 0) INTO xp_hold
    FROM storage_reservation
   WHERE experience_id = p_experience AND committed_at IS NULL AND released_at IS NULL;
  SELECT COUNT(*) INTO object_count
    FROM storage_object WHERE experience_id = p_experience;

  IF object_count >= p_max_objects THEN
    RETURN QUERY SELECT 'too-many-objects'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  IF xp_used + xp_hold + p_bytes > p_experience_limit THEN
    RETURN QUERY SELECT 'experience-full'::TEXT, NULL::UUID;
    RETURN;
  END IF;

  account_limit := storage_account_limit(p_account, p_now);
  SELECT COALESCE(SUM(o.bytes), 0) INTO account_used
    FROM storage_object o
    JOIN experience e ON e.id = o.experience_id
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

  INSERT INTO storage_reservation (id, account_id, experience_id, hash, bytes, window_start, created_at)
       VALUES (gen_random_uuid(), p_account, p_experience, p_hash, p_bytes, p_window, p_now)
    RETURNING id INTO claimed;

  RETURN QUERY SELECT 'reserved'::TEXT, claimed;
END
$storage_reserve$;

-- Turn a claim into stored bytes. A hash whose row already exists gains a reference rather than a second copy,
-- and the size must match the row it collides with: two different byte counts under one hash is a bug in the
-- caller, and charging for the larger one would hide it.
CREATE FUNCTION storage_commit(p_reservation UUID, p_now BIGINT)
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
   WHERE experience_id = claim.experience_id AND hash = claim.hash;
  IF existing IS NOT NULL AND existing <> claim.bytes THEN
    RETURN 'size-mismatch';
  END IF;

  INSERT INTO storage_object (experience_id, hash, bytes, refcount, committed_at)
       VALUES (claim.experience_id, claim.hash, claim.bytes, 1, p_now)
  ON CONFLICT (experience_id, hash) DO UPDATE
     SET refcount     = storage_object.refcount + 1,
         reclaim_after = NULL;

  UPDATE storage_reservation SET committed_at = p_now WHERE id = p_reservation;
  PERFORM budget_settle('r2_storage_bytes', claim.bytes, claim.window_start);
  RETURN 'committed';
END
$storage_commit$;

-- Abandon a claim. The bytes go back to the ceiling and the global line loses its reservation, which is what
-- makes a cancelled publish cost nothing rather than counting until the window resets.
CREATE FUNCTION storage_release(p_reservation UUID, p_now BIGINT)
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

-- Unpublish: every object of the experience loses one reference, and an object nothing references becomes
-- reclaimable after seven days. The row stays so a re-publish inside the window finds the bytes still there.
CREATE FUNCTION storage_retire(p_experience UUID, p_now BIGINT)
RETURNS BIGINT
LANGUAGE plpgsql AS $storage_retire$
DECLARE
  retired BIGINT;
BEGIN
  WITH changed AS (
    UPDATE storage_object
       SET refcount      = GREATEST(refcount - 1, 0),
           reclaim_after = CASE WHEN refcount <= 1 THEN p_now + 604800 ELSE reclaim_after END
     WHERE experience_id = p_experience
    RETURNING 1
  )
  SELECT COUNT(*) INTO retired FROM changed;
  RETURN retired;
END
$storage_retire$;

-- The collector. Deletes only objects that reached zero references and outlived their window, so the gate it
-- released is released when the bytes are really gone rather than when somebody asked for it.
CREATE FUNCTION storage_sweep(p_now BIGINT)
RETURNS BIGINT
LANGUAGE plpgsql AS $storage_sweep$
DECLARE
  removed BIGINT;
BEGIN
  WITH gone AS (
    DELETE FROM storage_object
     WHERE refcount <= 0 AND reclaim_after IS NOT NULL AND reclaim_after <= p_now
    RETURNING 1
  )
  SELECT COUNT(*) INTO removed FROM gone;
  RETURN removed;
END
$storage_sweep$;
