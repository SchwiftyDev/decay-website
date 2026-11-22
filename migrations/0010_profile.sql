-- The two facts a finished account has that Discord cannot give us: the display name the person chose and the date
-- they were born. Both are nullable because a Discord sign-in has to create the row before the person has answered,
-- and "signed in" stops being the same thing as "has an account": an account with either column NULL is sent back to
-- /welcome for every page until it is finished, so a half-made account cannot use the site and cannot be mistaken for
-- a complete one.
--
-- The handle (username) is not nullable once the profile is finished, but it already exists as the unique public
-- name; nothing here duplicates it. The date is text in ISO form rather than a DATE so the stored value, the form
-- value and the check are the same three characters wide string, and no timezone can move somebody's birthday.

ALTER TABLE account ADD COLUMN display_name TEXT
  CHECK (display_name IS NULL OR char_length(display_name) BETWEEN 1 AND 32);

ALTER TABLE account ADD COLUMN date_of_birth TEXT
  CHECK (date_of_birth IS NULL OR date_of_birth ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

-- Finding the accounts that still need the profile step. Partial, because a finished account is the common case and
-- the index is only ever asked about the other one.
CREATE INDEX account_unfinished_idx ON account (created_at)
  WHERE handle IS NULL OR display_name IS NULL OR date_of_birth IS NULL;
