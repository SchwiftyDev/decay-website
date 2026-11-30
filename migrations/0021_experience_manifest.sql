-- A published experience's head: the manifest hash a launcher fetches, the document hash a shard loads, the mirrors that
-- serve those bytes, and the creator key that signed the manifest (R-MANIFEST-PUBLISH).
--
-- The site holds no bundle bytes and parses no document (R-PUBLISH-TRUST, R-ONE-VALIDATOR). It holds the name -> hashes
-- mapping, which is the one thing a directory is, and `previous_hash` is what makes a publish a compare-and-swap: two
-- editors that both read the same head cannot both write it, because the second one's `previous` no longer matches.
--
-- Retention is reference-based and falls out of the history table rather than out of a second counter. A head move does
-- not release the previous bundle's objects, so a shard still running the old manifest keeps its bytes; the history is
-- the record of every hash this experience has ever published, and it is append-only on purpose.
CREATE TABLE experience_manifest (
  experience_id UUID PRIMARY KEY REFERENCES experience (id) ON DELETE CASCADE,
  -- The manifest hash: the root the chunks hang off, the same 64 lowercase hex the storage ledger keys objects by.
  manifest_hash TEXT NOT NULL CHECK (manifest_hash ~ '^[0-9a-f]{64}$'),
  -- The document hash: what a shard loads, by `document_store.h`'s spelling.
  document_hash TEXT NOT NULL CHECK (document_hash ~ '^[0-9a-f]{64}$'),
  -- The head this one replaced, as the writer named it. Absent for the first publish.
  previous_hash TEXT CHECK (previous_hash IS NULL OR previous_hash ~ '^[0-9a-f]{64}$'),
  -- Where the bytes can be fetched. Bounded because the list is caller-authored, and one mirror at least, because a
  -- manifest nobody can fetch is a game nobody can install.
  -- `cardinality` rather than `array_length`: an empty array's length is NULL, and a CHECK that evaluates to NULL passes,
  -- so the empty list this column must refuse would have been accepted by the first version of this line.
  mirrors TEXT[] NOT NULL CHECK (cardinality(mirrors) BETWEEN 1 AND 8),
  -- The creator key's fingerprint and its signature over the manifest bytes (Ed25519, hex). The origin records them and
  -- does not verify them: it has no bundle bytes to check, and the launcher verifies against the fingerprint the listing
  -- names (R-PUBLISH-TRUST).
  signer TEXT NOT NULL CHECK (signer ~ '^[0-9a-f]{64}$'),
  signature TEXT NOT NULL CHECK (signature ~ '^[0-9a-f]{128}$'),
  published_at BIGINT NOT NULL
);

-- Every head this experience has ever had. Append-only: the row a running shard's bundle depends on is the reason the
-- bytes are still there, so nothing above retention may delete one of these.
CREATE TABLE experience_manifest_history (
  id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  experience_id UUID NOT NULL REFERENCES experience (id) ON DELETE CASCADE,
  manifest_hash TEXT NOT NULL CHECK (manifest_hash ~ '^[0-9a-f]{64}$'),
  document_hash TEXT NOT NULL CHECK (document_hash ~ '^[0-9a-f]{64}$'),
  published_at BIGINT NOT NULL
);

CREATE INDEX experience_manifest_history_experience_idx
  ON experience_manifest_history (experience_id, published_at DESC);
CREATE INDEX experience_manifest_history_manifest_idx
  ON experience_manifest_history (manifest_hash);
CREATE INDEX experience_manifest_history_document_idx
  ON experience_manifest_history (document_hash);

-- Rewriting a history row would break the retention argument above, so the table refuses it. Deletion is allowed because
-- erasing an account has to be able to reach everything it left behind (0019's rule), and because a row that is gone
-- releases nothing the sweep had not already seen.
CREATE FUNCTION experience_manifest_history_append_only()
RETURNS TRIGGER
LANGUAGE plpgsql AS $experience_manifest_history_append_only$
BEGIN
  RAISE EXCEPTION 'experience_manifest_history is append-only';
END
$experience_manifest_history_append_only$;

CREATE TRIGGER experience_manifest_history_no_update
  BEFORE UPDATE ON experience_manifest_history
  FOR EACH ROW EXECUTE FUNCTION experience_manifest_history_append_only();
