-- Erasure has to reach everything an account left behind, and two things did not.
--
-- user_number_redirect records a number move so the old path can 301. It was the one row that named an account with no
-- delete rule, so `Accounts::erase` failed on a foreign key violation for any account that had ever moved number,
-- instead of erasing it. A redirect only means something while the account it points at exists: once that row is gone
-- the old path is a 404 either way, so the redirect goes with it.
ALTER TABLE user_number_redirect
  DROP CONSTRAINT user_number_redirect_account_id_fkey,
  ADD CONSTRAINT user_number_redirect_account_id_fkey
    FOREIGN KEY (account_id) REFERENCES account (id) ON DELETE CASCADE;

-- An asset version was the only thing naming a content object, and nothing released that reference. Deleting an asset,
-- or erasing the account that owned it, left the content_object row at refcount 1 forever, so the seven day window the
-- spine defines could never start and the bytes were never reclaimable. The trigger spends the reference the spine's
-- own `content_object_unlink` already knows how to drop; the sweep below is what finally removes the row, and it
-- repeats the reference test so a trigger that failed to run cannot delete bytes another version still names.
CREATE FUNCTION content_object_release()
RETURNS TRIGGER
LANGUAGE plpgsql AS $content_object_release$
BEGIN
  PERFORM content_object_unlink(OLD.content_hash, (EXTRACT(EPOCH FROM now()) * 1000)::BIGINT);
  RETURN OLD;
END
$content_object_release$;

CREATE TRIGGER asset_version_content_released
  AFTER DELETE ON asset_version
  FOR EACH ROW EXECUTE FUNCTION content_object_release();

CREATE FUNCTION content_object_sweep(p_now BIGINT)
RETURNS BIGINT
LANGUAGE plpgsql AS $content_object_sweep$
DECLARE
  removed BIGINT;
BEGIN
  WITH gone AS (
    DELETE FROM content_object o
     WHERE o.refcount <= 0
       AND o.reclaim_after IS NOT NULL
       AND o.reclaim_after <= p_now
       AND NOT EXISTS (SELECT 1 FROM asset_version v WHERE v.content_hash = o.hash)
    RETURNING 1
  )
  SELECT count(*) INTO removed FROM gone;
  RETURN removed;
END
$content_object_sweep$;
