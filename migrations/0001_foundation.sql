-- Foundation schema. Web-owned data only.
-- The web database never stores balances, wallets, inventory or player state.
-- Run with the migration role; the app role has no DDL privileges.

CREATE TABLE web_session (
  session_hash BYTEA PRIMARY KEY CHECK (octet_length(session_hash) = 32),
  subject_pseudonym TEXT NOT NULL CHECK (char_length(subject_pseudonym) BETWEEN 1 AND 64),
  auth_level TEXT NOT NULL CHECK (auth_level IN ('authenticated', 'recently_authenticated', 'staff')),
  amr TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
  issued_at BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  revoked_at BIGINT,
  CHECK (expires_at > issued_at)
);

CREATE INDEX web_session_subject_idx ON web_session (subject_pseudonym);
CREATE INDEX web_session_expiry_idx ON web_session (expires_at);

CREATE TABLE outbox (
  id UUID PRIMARY KEY,
  topic TEXT NOT NULL CHECK (char_length(topic) BETWEEN 1 AND 64),
  idempotency_key TEXT NOT NULL UNIQUE CHECK (char_length(idempotency_key) BETWEEN 16 AND 128),
  payload JSONB NOT NULL,
  created_at BIGINT NOT NULL,
  claimed_at BIGINT,
  completed_at BIGINT,
  attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  last_error TEXT CHECK (char_length(last_error) <= 512)
);

CREATE INDEX outbox_pending_idx ON outbox (created_at) WHERE completed_at IS NULL;

CREATE TABLE idempotency_key (
  key TEXT PRIMARY KEY CHECK (char_length(key) BETWEEN 16 AND 128),
  scope TEXT NOT NULL CHECK (char_length(scope) BETWEEN 1 AND 64),
  request_hash BYTEA NOT NULL CHECK (octet_length(request_hash) = 32),
  response_status INTEGER CHECK (response_status BETWEEN 100 AND 599),
  response_body JSONB,
  created_at BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  CHECK (expires_at > created_at)
);

CREATE INDEX idempotency_expiry_idx ON idempotency_key (expires_at);

CREATE TABLE audit_log (
  seq BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  at BIGINT NOT NULL,
  actor_pseudonym TEXT NOT NULL CHECK (char_length(actor_pseudonym) BETWEEN 1 AND 64),
  action TEXT NOT NULL CHECK (char_length(action) BETWEEN 1 AND 128),
  subject TEXT NOT NULL CHECK (char_length(subject) BETWEEN 1 AND 256),
  prev_hash BYTEA NOT NULL CHECK (octet_length(prev_hash) = 32),
  entry_hash BYTEA NOT NULL CHECK (octet_length(entry_hash) = 32),
  payload JSONB NOT NULL
);

CREATE INDEX audit_log_at_idx ON audit_log (at);
