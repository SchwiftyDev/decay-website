-- A0: identity and the budget gate.
--
-- Two things only, because both are preconditions for every later write path:
-- an account that a session can belong to, and one counter per Cloudflare free
-- line that a write must claim against. Nothing here stores balances, wallets,
-- inventory or player state. Recovery codes are hashed; passwords are argon2id.

CREATE TABLE account (
  id UUID PRIMARY KEY,
  pseudonym TEXT NOT NULL UNIQUE CHECK (char_length(pseudonym) BETWEEN 16 AND 64),
  handle TEXT UNIQUE CHECK (handle ~ '^[a-z0-9][a-z0-9_-]{2,31}$'),
  role TEXT NOT NULL CHECK (role IN ('player', 'creator', 'staff')),
  state TEXT NOT NULL CHECK (state IN ('active', 'suspended', 'deleted')),
  created_at BIGINT NOT NULL,
  deleted_at BIGINT,
  CHECK ((state = 'deleted') = (deleted_at IS NOT NULL))
);

-- A deleted account keeps its id and releases its handle; the partial index
-- makes a released handle immediately reusable while the row still exists.
CREATE INDEX account_handle_live_idx ON account (handle) WHERE state <> 'deleted';
CREATE INDEX account_created_idx ON account (created_at);

CREATE TABLE account_credential (
  account_id UUID PRIMARY KEY REFERENCES account (id) ON DELETE CASCADE,
  argon2id TEXT NOT NULL CHECK (argon2id LIKE '$argon2id$%' AND char_length(argon2id) BETWEEN 32 AND 512),
  updated_at BIGINT NOT NULL
);

-- Ten per account. The code id is the lookup prefix the client types; only the
-- hash of the rest is stored, so a database read cannot produce a working code.
CREATE TABLE recovery_code (
  account_id UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  code_id TEXT NOT NULL CHECK (char_length(code_id) BETWEEN 1 AND 16),
  argon2id TEXT NOT NULL CHECK (argon2id LIKE '$argon2id$%' AND char_length(argon2id) BETWEEN 32 AND 512),
  created_at BIGINT NOT NULL,
  used_at BIGINT,
  PRIMARY KEY (account_id, code_id)
);

CREATE INDEX recovery_code_unused_idx ON recovery_code (account_id) WHERE used_at IS NULL;

-- One row per metric and window. `used` is settled, `reserved` is claimed and
-- not yet spent; admission compares both against the cap, so a process cannot
-- spend the same unit twice and a crash loses a claim rather than a limit.
CREATE TABLE budget_meter (
  metric TEXT NOT NULL CHECK (char_length(metric) BETWEEN 1 AND 64),
  window_start BIGINT NOT NULL,
  used BIGINT NOT NULL DEFAULT 0 CHECK (used >= 0),
  reserved BIGINT NOT NULL DEFAULT 0 CHECK (reserved >= 0),
  blocked_at BIGINT,
  PRIMARY KEY (metric, window_start)
);

-- Claim `p_units` against `p_cap` for one metric window, atomically.
--
-- The row is created on first use and then locked for the rest of the
-- transaction, so two requests cannot both see room for the last unit. A window
-- that reached its cap records `blocked_at` and stays blocked for the rest of
-- that window: publish-delete-publish is not an unlock.
CREATE FUNCTION budget_admit(
  p_metric TEXT,
  p_units BIGINT,
  p_cap BIGINT,
  p_window BIGINT,
  p_now BIGINT
) RETURNS TEXT
LANGUAGE plpgsql AS $budget_admit$
DECLARE
  current_used     BIGINT;
  current_reserved BIGINT;
  current_blocked  BIGINT;
BEGIN
  IF p_units <= 0 THEN
    RETURN 'admitted';
  END IF;

  INSERT INTO budget_meter (metric, window_start)
       VALUES (p_metric, p_window)
  ON CONFLICT (metric, window_start) DO NOTHING;

  SELECT used, reserved, blocked_at
    INTO current_used, current_reserved, current_blocked
    FROM budget_meter
   WHERE metric = p_metric AND window_start = p_window
     FOR UPDATE;

  IF current_blocked IS NOT NULL THEN
    RETURN 'blocked';
  END IF;

  IF current_used + current_reserved + p_units > p_cap THEN
    UPDATE budget_meter
       SET blocked_at = p_now
     WHERE metric = p_metric AND window_start = p_window AND blocked_at IS NULL;
    RETURN 'blocked';
  END IF;

  UPDATE budget_meter
     SET reserved = reserved + p_units
   WHERE metric = p_metric AND window_start = p_window;
  RETURN 'admitted';
END
$budget_admit$;

-- Move a claim into `used` once the work happened.
CREATE FUNCTION budget_settle(p_metric TEXT, p_units BIGINT, p_window BIGINT)
RETURNS VOID
LANGUAGE plpgsql AS $budget_settle$
BEGIN
  IF p_units <= 0 THEN
    RETURN;
  END IF;
  UPDATE budget_meter
     SET reserved = GREATEST(reserved - p_units, 0),
         used     = used + p_units
   WHERE metric = p_metric AND window_start = p_window;
END
$budget_settle$;

-- Return the unspent tail of a claim. A lost tail over-counts, which is the
-- safe direction: the gate refuses early rather than late.
CREATE FUNCTION budget_release(p_metric TEXT, p_units BIGINT, p_window BIGINT)
RETURNS VOID
LANGUAGE plpgsql AS $budget_release$
BEGIN
  IF p_units <= 0 THEN
    RETURN;
  END IF;
  UPDATE budget_meter
     SET reserved = GREATEST(reserved - p_units, 0)
   WHERE metric = p_metric AND window_start = p_window;
END
$budget_release$;
