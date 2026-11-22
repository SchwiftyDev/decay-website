-- D51 revised: the external identity provider is Discord. The column already stores the provider's own opaque
-- subject, so only the allowed name changes; no username, email or avatar is stored either way.
--
-- 'google' stays allowed rather than being deleted: a row written by the old provider cannot be turned into a
-- Discord identity, and dropping it would be a destructive migration for a name nobody can sign in with.

ALTER TABLE account_identity DROP CONSTRAINT IF EXISTS account_identity_provider_check;
ALTER TABLE account_identity ADD CONSTRAINT account_identity_provider_check
  CHECK (provider IN ('discord', 'google'));
