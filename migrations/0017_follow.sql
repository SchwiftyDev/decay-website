-- D9: following, as one account pointing at another.
--
-- A follow is a one-way edge: no acceptance step, no pending state, and no row for a follow that was withdrawn. The
-- pair is the primary key, so following twice is one row and unfollowing is a delete. `followed` is indexed because
-- the only read the product makes is "who follows this person", plus the count on their profile.
--
-- A person cannot follow themselves; the CHECK refuses the row, and the store refuses before it writes. Following a
-- closed account is prevented by the cascade: the edge disappears with the account it names.

CREATE TABLE follow (
  follower UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  followed UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  created_at BIGINT NOT NULL,
  PRIMARY KEY (follower, followed),
  CHECK (follower <> followed)
);

CREATE INDEX follow_followed_idx ON follow (followed);
