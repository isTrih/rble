-- Ephemeral only. Removed with the voice lease, never part of an account's
-- permanent connection history or the durable event stream.
ALTER TABLE voice_sessions ADD COLUMN link_quality TEXT
    CHECK(link_quality IS NULL OR (length(link_quality)<=192 AND json_valid(link_quality)));
PRAGMA user_version=13;
