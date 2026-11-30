-- A game's public address carries a small number rather than a UUID, the same way a profile's does:
-- /games/1/natural-disaster-survival is something a person can read, type and shorten. The name after the number is
-- cosmetic - it is what the game is called today, not what the row is. The number is the row.
--
-- Numbers follow creation order, so game 3 was the third game claimed. A gap appears when a game is deleted; the
-- sequence is never reused, so a number always points at the same game or at nobody.
ALTER TABLE game ADD COLUMN game_number BIGINT;

UPDATE game AS g
SET game_number = numbered.position
FROM (
  SELECT id, row_number() OVER (ORDER BY created_at, id) AS position
  FROM game
) AS numbered
WHERE g.id = numbered.id;

CREATE SEQUENCE game_number_seq;

SELECT setval('game_number_seq', COALESCE((SELECT MAX(game_number) FROM game), 0) + 1, false);

ALTER TABLE game ALTER COLUMN game_number SET DEFAULT nextval('game_number_seq');
ALTER TABLE game ALTER COLUMN game_number SET NOT NULL;
ALTER TABLE game ADD CONSTRAINT game_game_number_key UNIQUE (game_number);
