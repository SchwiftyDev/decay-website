-- D9: friendship, as two accounts and one direction.
--
-- A request is a row, not a pending state on the account: `pending` means one person asked and the other has not
-- answered, and `accepted` means both did. The row keeps the direction that was asked, so the requests page can say
-- who asked whom, and the pair index makes the reverse direction impossible to store twice: two rows for one pair
-- would let an accept and a remove disagree about whether the two are friends.
--
-- Removal deletes the row. There is no `removed` state, because "was a friend once" is not something the product
-- shows and a resurrected request should be an ordinary new request.
--
-- The target must be a live account. The store checks `account.state` before the insert, and the foreign key keeps
-- a deleted account from leaving a request behind; a closed account's row disappears with its cascade.

CREATE TABLE friendship (
  requester UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  addressee UUID NOT NULL REFERENCES account (id) ON DELETE CASCADE,
  state TEXT NOT NULL CHECK (state IN ('pending', 'accepted')),
  created_at BIGINT NOT NULL,
  updated_at BIGINT NOT NULL,
  PRIMARY KEY (requester, addressee),
  CHECK (requester <> addressee)
);

-- One row per unordered pair, whichever direction it was asked in.
CREATE UNIQUE INDEX friendship_pair_idx
  ON friendship (LEAST(requester, addressee), GREATEST(requester, addressee));

-- Incoming requests, and the friends list's two directions.
CREATE INDEX friendship_addressee_idx ON friendship (addressee, state);
CREATE INDEX friendship_requester_idx ON friendship (requester, state);
