-- The content object's release window was written in milliseconds while every other window in the schema is seconds.
--
-- 0019's trigger used `extract(epoch from now()) * 1000`, so `reclaim_after` landed around 1.7e12. `content_object_sweep`
-- takes the same instant the avatar and storage sweeps take, which is Unix seconds, so a released object could never
-- come due: the row was scheduled for a window a thousand times longer than the one the plan promises. The function is
-- replaced rather than dropped, so the trigger keeps pointing at it.
CREATE OR REPLACE FUNCTION content_object_release()
RETURNS TRIGGER
LANGUAGE plpgsql AS $content_object_release$
BEGIN
  PERFORM content_object_unlink(OLD.content_hash, (EXTRACT(EPOCH FROM now()))::BIGINT);
  RETURN OLD;
END
$content_object_release$;

-- Rows written in the minutes 0019 was live carry the millisecond value. Nothing in production ran that path yet, but a
-- database that did would otherwise keep them for a thousand weeks, so clamp them to the same seven day window from
-- the moment they were released.
UPDATE content_object
   SET reclaim_after = (EXTRACT(EPOCH FROM now()))::BIGINT + 604800
 WHERE reclaim_after > 100000000000;
