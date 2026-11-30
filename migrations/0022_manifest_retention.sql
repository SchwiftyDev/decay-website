-- Reference-based retention (R-MANIFEST-PUBLISH): an object stays while a published manifest names it, not only while the
-- creator's current head does.
--
-- `storage_sweep` deleted every object that reached zero references. A head move never releases the previous bundle's
-- objects, so the bytes of a superseded manifest survived - but only because nothing had released them yet, which is an
-- absence rather than a rule. This makes it a rule: a hash any `experience_manifest_history` row names is not collected,
-- even at zero references. That is what keeps a shard still running last week's manifest alive after the creator
-- published twice more.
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
             SELECT 1 FROM experience_manifest_history h
              WHERE h.manifest_hash = o.hash OR h.document_hash = o.hash
           )
    RETURNING 1
  )
  SELECT COUNT(*) INTO removed FROM gone;
  RETURN removed;
END
$storage_sweep$;

-- The consult runs once per candidate object, so the columns it reads get the index. The history's own indexes are on
-- (experience_id, published_at) and on each hash separately; the sweep needs the hash ones, which 0021 already created.
COMMENT ON FUNCTION storage_sweep(BIGINT) IS
  'Collects unreferenced storage objects, except a hash a published manifest history still names (R-MANIFEST-PUBLISH).';
