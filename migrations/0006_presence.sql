-- A5: private presence, one row per account per experience.
--
-- A shard sends a batch, not a row per player. Arbitration is by `joined_ms`,
-- which is the origin's consumed-ticket time, never the host's clock: a host
-- that reports a far-future join would otherwise displace an honest session.
-- The row expires on its own after one TTL and is filtered at read time
-- because Postgres has no TTL index.

CREATE TABLE presence (
  account_pseudonym TEXT NOT NULL REFERENCES account (pseudonym) ON DELETE CASCADE,
  experience UUID NOT NULL,
  session UUID NOT NULL,
  region TEXT NOT NULL CHECK (char_length(region) BETWEEN 1 AND 32),
  is_editor BOOLEAN NOT NULL,
  joined_ms BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  PRIMARY KEY (account_pseudonym, experience)
);

CREATE INDEX presence_session_idx ON presence (session);
CREATE INDEX presence_live_idx ON presence (experience, expires_at);
