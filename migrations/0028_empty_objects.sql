-- A cooked bundle contains empty files, and an empty file has a hash.
--
-- The ledger was written with `bytes > 0` on both the reservation and the stored object, and the route refused a
-- zero-byte slot. Measured: a real cooked bundle names five zero-byte blob tables (`font_blobs.bin`, `mesh_blobs.bin`,
-- `skel_blobs.bin`, `texture_blobs.bin`, `vrm_blobs.bin`) because a bundle with no fonts has no font bytes, and
-- `POST /v1/upload/reserve` answered `bad_request` for a head that named them - so the first real publish could not
-- reserve its own manifest.
--
-- Zero is a length, not an absence: the object exists, it is named by the SHA-256 of nothing, and a store that refuses
-- it forces every publisher to special-case a file the cooker wrote. It costs zero bytes and the ceilings are about
-- bytes, so nothing else changes.
--
-- The reservation's `bytes > 0` also guarded against a caller reserving nothing for something; that guard is the
-- route's (a hash must match the bytes it receives), and the digest is the same test for an empty body.

ALTER TABLE storage_object DROP CONSTRAINT IF EXISTS storage_object_bytes_check;
ALTER TABLE storage_object ADD CONSTRAINT storage_object_bytes_check
  CHECK (bytes >= 0 AND bytes <= 4194304);

ALTER TABLE storage_reservation DROP CONSTRAINT IF EXISTS storage_reservation_bytes_check;
ALTER TABLE storage_reservation ADD CONSTRAINT storage_reservation_bytes_check
  CHECK (bytes >= 0);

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

  IF p_bytes < 0 OR p_bytes > p_object_limit THEN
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
