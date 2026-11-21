-- A2: editor device authorization and refresh chains.
--
-- Two tables, and neither holds a credential that can be replayed from a
-- database read alone. The device code is stored as a SHA-256 hash; the user
-- code is a short typed value that is spent by the first approval. A refresh
-- chain stores a counter, not a token: `next = HMAC(key, chain_id, counter)`, so
-- a row read cannot mint a working refresh token, and D11's grace window is a
-- comparison of counters rather than a table of successors.

CREATE TABLE device_code (
  id UUID PRIMARY KEY,
  code_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(code_hash) = 32),
  user_code TEXT NOT NULL CHECK (user_code ~ '^[A-Z0-9]{8}$'),
  device_name TEXT NOT NULL CHECK (char_length(device_name) BETWEEN 1 AND 64),
  platform TEXT NOT NULL CHECK (platform IN ('windows', 'linux', 'macos')),
  created_at BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  last_poll_at BIGINT,
  approved_account TEXT REFERENCES account (pseudonym) ON DELETE CASCADE,
  approved_at BIGINT,
  consumed_at BIGINT,
  CHECK (expires_at > created_at),
  CHECK ((approved_account IS NULL) = (approved_at IS NULL)),
  CHECK (approved_at IS NULL OR approved_at >= created_at)
);

-- A user code is only typed while its request is still waiting. The partial
-- index keeps that lookup small and makes a spent code invisible.
CREATE INDEX device_code_live_user_idx
  ON device_code (user_code)
  WHERE consumed_at IS NULL AND approved_at IS NULL;
CREATE INDEX device_code_expiry_idx ON device_code (expires_at);

CREATE TABLE device_chain (
  id UUID PRIMARY KEY,
  account_pseudonym TEXT NOT NULL REFERENCES account (pseudonym) ON DELETE CASCADE,
  counter BIGINT NOT NULL DEFAULT 0 CHECK (counter >= 0),
  created_at BIGINT NOT NULL,
  last_rotation BIGINT NOT NULL,
  revoked_at BIGINT,
  CHECK (last_rotation >= created_at)
);

CREATE INDEX device_chain_account_idx ON device_chain (account_pseudonym);
CREATE INDEX device_chain_live_idx ON device_chain (account_pseudonym) WHERE revoked_at IS NULL;
