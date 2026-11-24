-- D10: favourites, an account's own saved assets.
--
-- The pair is the primary key, so saving twice is one row and unsaving is a delete. A favourite is a pointer, not a
-- purchase: it grants nothing and has no pending state. The asset may later be hidden or removed, which the read
-- filters with the same visibility rule as the catalog. Both sides cascade, so an erased account or asset takes the
-- pointer with it.

CREATE TABLE favourite (
  account UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  asset UUID NOT NULL REFERENCES asset (id) ON DELETE CASCADE,
  created_at BIGINT NOT NULL,
  PRIMARY KEY (account, asset)
);

CREATE INDEX favourite_created_idx ON favourite (account, created_at DESC);
