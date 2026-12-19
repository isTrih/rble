-- Existing and legacy voice channels are guarded until the native server
-- explicitly confirms that no inherited ACL can restrict offline access.
ALTER TABLE channels ADD COLUMN native_guard INTEGER NOT NULL DEFAULT 1 CHECK(native_guard IN (0,1));
ALTER TABLE channels ADD COLUMN forum INTEGER NOT NULL DEFAULT 0 CHECK(forum IN (0,1) AND (NOT forum OR NOT voice_only));
CREATE INDEX room_members ON voice_sessions(instance,last_seen) WHERE instance IS NOT NULL;
CREATE INDEX active_directory ON channels(server,channel,archived);
CREATE TABLE topics(
    id INTEGER PRIMARY KEY,
    instance TEXT NOT NULL REFERENCES channels(instance),
    title TEXT NOT NULL,
    tags TEXT NOT NULL CHECK(json_valid(tags) AND json_type(tags)='array'),
    locked INTEGER NOT NULL DEFAULT 0 CHECK(locked IN (0,1)),
    archived INTEGER NOT NULL DEFAULT 0 CHECK(archived IN (0,1)),
    pinned INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0,1)),
    last_message INTEGER NOT NULL,
    UNIQUE(instance,id),
    FOREIGN KEY(instance,id) REFERENCES messages(instance,id),
    FOREIGN KEY(instance,last_message) REFERENCES messages(instance,id)
) STRICT;
CREATE INDEX topic_activity ON topics(instance,pinned DESC,last_message DESC);
ALTER TABLE messages ADD COLUMN topic INTEGER REFERENCES topics(id);
CREATE INDEX topic_history ON messages(instance,topic,id DESC);
CREATE TABLE channel_reads(
    account INTEGER NOT NULL REFERENCES accounts(id),
    instance TEXT NOT NULL REFERENCES channels(instance),
    message INTEGER NOT NULL,
    PRIMARY KEY(account,instance),
    FOREIGN KEY(instance,message) REFERENCES messages(instance,id)
) STRICT, WITHOUT ROWID;
UPDATE roles SET permissions=permissions | (1 << 10) WHERE id=1 AND protected=1;
UPDATE roles SET permissions=permissions | (1 << 22) WHERE id=2 AND protected=1;
PRAGMA user_version=10;
