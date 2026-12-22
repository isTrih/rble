-- Bind to the stable directory instance, never a recycled voice channel id.
-- The existing emoji remains the fallback and survives picture changes.
CREATE TABLE channel_icons(
    instance TEXT PRIMARY KEY REFERENCES channels(instance) ON DELETE CASCADE,
    upload_id INTEGER NOT NULL UNIQUE REFERENCES upload_intents(id)
) STRICT;
PRAGMA user_version=23;
