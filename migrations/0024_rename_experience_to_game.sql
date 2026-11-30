-- The thing a person plays is a game, in the page, the link, the code and here. The schema was written with the old
-- word; this renames it rather than leaving the database speaking one language and every query another.
--
-- A rename, not a copy: no row moves, no index is rebuilt, and every foreign key follows the table it names.
ALTER TABLE experience RENAME TO game;
ALTER TABLE experience_manifest RENAME TO game_manifest;
ALTER TABLE experience_manifest_history RENAME TO game_manifest_history;

-- The published-games view (0014) reads the table, so Postgres rewrites its query with the rename; only its name still
-- carries the old word.
ALTER VIEW experience_published RENAME TO game_published;

-- Every column that named a game, in whichever table holds it. A list written by hand would be a list that a later
-- migration could outgrow, so this asks the catalogue what the columns are called now and renames each one.
DO $rename_game_columns$
DECLARE
  column_record RECORD;
BEGIN
  FOR column_record IN
    SELECT table_name, column_name
      FROM information_schema.columns
     WHERE table_schema = current_schema()
       AND column_name IN ('experience', 'experience_id')
  LOOP
    EXECUTE format(
      'ALTER TABLE %I RENAME COLUMN %I TO %I',
      column_record.table_name,
      column_record.column_name,
      CASE column_record.column_name WHEN 'experience_id' THEN 'game_id' ELSE 'game' END
    );
  END LOOP;
END
$rename_game_columns$;

-- The append-only trigger keeps its OID through the table rename; only the function's own name still carries the old
-- word, and a reader looking for the rule should find it under the table it protects.
ALTER FUNCTION experience_manifest_history_append_only() RENAME TO game_manifest_history_append_only;
