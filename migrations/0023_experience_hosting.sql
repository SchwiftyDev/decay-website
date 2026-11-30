-- The document's three page facts, stored where the publish that read them writes (R-HOST-AXES, R-LISTING-SCOPE,
-- R-DIRECTORY-OWNER).
--
-- `host` is who runs the simulation and `listing` is the author's page visibility; both were authored fields with no
-- reader on the site, which is why every experience page said "Play on this PC" whatever its document said. `directory`
-- is the URL of the experience's session directory - the origin stores the URL and no rows, and a page asks the host
-- authority rather than keeping a second catalogue.
--
-- They live on the head rather than on `experience` because they are publish facts: a republish that changes the host,
-- the listing or the directory changes the head, and the compare-and-swap that decides which publish won already writes
-- this row. A row with no head (an experience that has never published) reads the defaults in the query, which are the
-- values every document that never wrote the field means.
ALTER TABLE experience_manifest
  ADD COLUMN host TEXT NOT NULL DEFAULT 'client'
    CHECK (host IN ('client', 'dedicated')),
  ADD COLUMN listing TEXT NOT NULL DEFAULT 'public'
    CHECK (listing IN ('public', 'unlisted', 'closed')),
  -- Empty is "publishes no directory". A stated one is `https://` with a public name and a path, which is the grammar
  -- `engine/doc/hosting.h` enforces at publish; the length cap is the catalogue file's own.
  ADD COLUMN directory TEXT NOT NULL DEFAULT ''
    CHECK (char_length(directory) <= 200);

COMMENT ON COLUMN experience_manifest.host IS
  'Who runs the simulation (R-HOST-AXES): client or dedicated, read from Clients.host at publish.';
COMMENT ON COLUMN experience_manifest.listing IS
  'The author''s page visibility (R-LISTING-SCOPE): public, unlisted or closed, read from Clients.listing at publish.';
COMMENT ON COLUMN experience_manifest.directory IS
  'The session-directory URL (R-DIRECTORY-OWNER), or empty. The page fetches it with EgressClient.';
