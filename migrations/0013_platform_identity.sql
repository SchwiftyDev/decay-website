-- 0013: the platform account's identity, and the private account key.
--
-- No INSERT here. The platform row is created by `decay-web schema-flush --apply`, which is the
-- only command that can free number 1 and the only place the uniqueness conflict is resolved. A
-- migration that inserted `user_number = 1` would abort on every database where 1 is taken, which
-- is a deploy that works on a fresh laptop and fails on the real one.

ALTER TABLE account DROP CONSTRAINT account_role_check;
ALTER TABLE account ADD CONSTRAINT account_role_check
  CHECK (role IN ('player', 'creator', 'staff', 'system'));

-- The engine keys its avatar snapshot by a uint64. The key is 60 bits of the account UUID,
-- big-endian, top four bits cleared: exactly the first 15 hex digits read as an integer, so the
-- Rust derivation and this SQL cannot disagree. The platform UUID begins with 15 zero digits, so
-- its key is 0 by construction; the CHECK keeps 0 unique to the platform row.
ALTER TABLE account ADD COLUMN account_key BIGINT;
UPDATE account
   SET account_key = ('x' || substr(replace(id::text, '-', ''), 1, 15))::bit(60)::bigint;
ALTER TABLE account ALTER COLUMN account_key SET NOT NULL;
ALTER TABLE account ADD CONSTRAINT account_key_unique UNIQUE (account_key);
ALTER TABLE account ADD CONSTRAINT account_key_platform_only
  CHECK (role = 'system' OR account_key <> 0);

-- A number move that has to happen once, recorded so the old path can 301 instead of 404. The
-- handle travels with it: a number alone cannot tell /users/1/old-name from /users/1/decay.
CREATE TABLE user_number_redirect (
  old_number BIGINT PRIMARY KEY,
  old_handle TEXT NOT NULL,
  new_number BIGINT NOT NULL,
  account_id UUID NOT NULL REFERENCES account (id),
  moved_at BIGINT NOT NULL
);

-- `system` is not a role a person can be given: it is the platform row's identity. The fixed UUID
-- is chosen rather than generated, so every environment agrees which row that is.
ALTER TABLE account ADD CONSTRAINT account_system_identity
  CHECK ((role = 'system') = (id = '00000000-0000-0000-0000-000000000001'));

-- The platform handle is reserved from the moment this migration runs. `NOT VALID` keeps the
-- migration honest on a database where somebody already took the name: it refuses every new row
-- and every update, and it does not pretend to have checked the past.
ALTER TABLE account ADD CONSTRAINT account_handle_reserved
  CHECK (handle IS DISTINCT FROM 'decay' OR role = 'system') NOT VALID;

CREATE FUNCTION account_protect_system() RETURNS trigger
LANGUAGE plpgsql AS $account_protect_system$
BEGIN
  IF NEW.role = 'system' AND OLD.role <> 'system' THEN
    RAISE EXCEPTION 'no account can be promoted to the platform account';
  END IF;
  IF OLD.role = 'system' AND (TG_OP = 'DELETE'
      OR NEW.id <> OLD.id
      OR NEW.role <> OLD.role
      OR NEW.state <> OLD.state
      OR NEW.handle IS DISTINCT FROM OLD.handle
      OR NEW.user_number <> OLD.user_number
      OR NEW.account_key <> OLD.account_key) THEN
    RAISE EXCEPTION 'the platform account cannot be deleted, closed, renamed or renumbered';
  END IF;
  RETURN COALESCE(NEW, OLD);
END
$account_protect_system$;

CREATE TRIGGER account_system_guard
  BEFORE UPDATE OR DELETE ON account
  FOR EACH ROW EXECUTE FUNCTION account_protect_system();
