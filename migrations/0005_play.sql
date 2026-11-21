-- A4: account-bound launch codes, durable across a deploy.
--
-- A launch code is a capability for exactly one account and one experience. The
-- row keeps the account so an exchange can compare it with the redeeming
-- launcher's device chain, and keeps the consumed `jti` because presence is
-- checked against a consumed ticket, not against a client's claim (§6).
--
-- The code itself is stored as a hash. A mismatched account or origin leaves
-- `consumed_at` null, so the rightful holder can still spend it.

CREATE TABLE launch_code (
  code_hash BYTEA PRIMARY KEY CHECK (octet_length(code_hash) = 32),
  account_pseudonym TEXT NOT NULL REFERENCES account (pseudonym) ON DELETE CASCADE,
  experience UUID NOT NULL,
  origin TEXT NOT NULL CHECK (char_length(origin) BETWEEN 8 AND 255),
  jti UUID NOT NULL,
  created_at BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  consumed_at BIGINT,
  consumed_jti UUID,
  CHECK (expires_at > created_at),
  CHECK ((consumed_at IS NULL) = (consumed_jti IS NULL))
);

CREATE INDEX launch_code_expiry_idx ON launch_code (expires_at);
CREATE INDEX launch_code_account_idx ON launch_code (account_pseudonym);
