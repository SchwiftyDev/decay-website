-- D5/D7: publishing writes the listing, and a game is an asset whose slot is `head`.
--
-- The market has always listed `asset` rows, and publishing wrote only `game_manifest`. A published game was therefore
-- invisible for exactly as long as nobody remembered the second write - which is the defect this migration's column
-- and the publish path's listing sync exist to close. The row shape is the one a body and a hat already have: kind,
-- slug, title, current version pointing at the bytes. `asset.game_id` is what makes the listing findable from the game
-- it belongs to, and the partial unique index is what makes it exactly one listing per game however many times the
-- game is republished.
ALTER TABLE asset ADD COLUMN game_id UUID REFERENCES game (id) ON DELETE CASCADE;

CREATE UNIQUE INDEX asset_game_idx ON asset (game_id) WHERE game_id IS NOT NULL;

-- The kind registry's first authored rows. 0014 deliberately inserted none, because a kind is a permanent contract
-- and it wanted the cooker to author the first ones. Publishing a game is that author: a game is installed from a
-- head, a body is resolved onto a rig, an animation pack is equipped by the states a humanoid has, and a garment is
-- worn at an attach joint. Those are the four purposes a first-party listing can have today.
INSERT INTO asset_kind (kind, capabilities, manifest_schema, validation_profile, runtime_policy, created_at)
VALUES
    ('game',      ARRAY['head', 'install'],        'game-manifest/1',    'publish',    'install',
     (EXTRACT(EPOCH FROM NOW()) * 1000)::BIGINT),
    ('body',      ARRAY['body', 'skin'],           'body-manifest/1',    'rig',        'resolve',
     (EXTRACT(EPOCH FROM NOW()) * 1000)::BIGINT),
    ('animation', ARRAY['animation', 'equip'],     'animation-pack/1',   'rig-states', 'equip',
     (EXTRACT(EPOCH FROM NOW()) * 1000)::BIGINT),
    ('garment',   ARRAY['accessory', 'equip'],     'garment-manifest/1', 'attach',     'wear',
     (EXTRACT(EPOCH FROM NOW()) * 1000)::BIGINT)
ON CONFLICT (kind) DO NOTHING;
