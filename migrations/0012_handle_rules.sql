-- Usernames follow one visible rule: lower-case letters and numbers, with at
-- most one underscore, never first or last. The application checks the same
-- rule; this constraint is the backstop for anything that writes directly.
ALTER TABLE account DROP CONSTRAINT IF EXISTS account_handle_check;
ALTER TABLE account ADD CONSTRAINT account_handle_check CHECK (
    handle ~ '^[a-z0-9][a-z0-9_]{1,30}[a-z0-9]$'
    AND length(handle) - length(replace(handle, '_', '')) <= 1
);
