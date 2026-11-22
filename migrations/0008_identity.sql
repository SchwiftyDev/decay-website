-- A8 (identity links): accounts that sign in with an external provider.
--
-- An account may have no password at all. The identity is then the credential, and it is stored as the provider's own
-- opaque subject - never an email, so this table cannot become a contact list and a dump of it names nobody.

CREATE TABLE account_identity (
  provider TEXT NOT NULL CHECK (provider IN ('google')),
  subject TEXT NOT NULL CHECK (char_length(subject) BETWEEN 1 AND 128),
  account_id UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  created_at BIGINT NOT NULL,
  PRIMARY KEY (provider, subject)
);

CREATE INDEX account_identity_account_idx ON account_identity (account_id);
