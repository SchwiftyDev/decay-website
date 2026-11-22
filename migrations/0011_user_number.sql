-- Public profile paths carry a small number rather than a UUID: /users/12/moon is something a person can read and
-- type. Numbers follow creation order, so account 12 was the twelfth account created. A gap appears when an account is
-- deleted; the sequence is never reused, so a number always points at the same person or at nobody.
ALTER TABLE account ADD COLUMN user_number BIGINT;

UPDATE account AS a
SET user_number = numbered.position
FROM (
  SELECT id, row_number() OVER (ORDER BY created_at, id) AS position
  FROM account
) AS numbered
WHERE a.id = numbered.id;

CREATE SEQUENCE account_user_number_seq;

SELECT setval('account_user_number_seq', COALESCE((SELECT MAX(user_number) FROM account), 0) + 1, false);

ALTER TABLE account ALTER COLUMN user_number SET DEFAULT nextval('account_user_number_seq');
ALTER TABLE account ALTER COLUMN user_number SET NOT NULL;
ALTER TABLE account ADD CONSTRAINT account_user_number_key UNIQUE (user_number);
