-- A6: daily rollups. One row per experience per day, written by the rollup job
-- from immutable raw bundles. Raw analytics live in R2, not here; this table is
-- only what a dashboard reads, so it holds counts and never a player identity.

CREATE TABLE game_daily (
  experience UUID NOT NULL REFERENCES experience (id) ON DELETE CASCADE,
  day BIGINT NOT NULL CHECK (day >= 0),
  sessions INTEGER NOT NULL CHECK (sessions >= 0),
  players INTEGER NOT NULL CHECK (players >= 0),
  playtime_ms BIGINT NOT NULL CHECK (playtime_ms >= 0),
  peak_players INTEGER NOT NULL CHECK (peak_players >= 0),
  crashes INTEGER NOT NULL CHECK (crashes >= 0),
  refusals INTEGER NOT NULL CHECK (refusals >= 0),
  median_session_ms BIGINT NOT NULL CHECK (median_session_ms >= 0),
  PRIMARY KEY (experience, day)
);

CREATE INDEX game_daily_day_idx ON game_daily (day);
