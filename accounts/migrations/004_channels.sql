-- Channel numbers can be reused by Murmur. An instance is a UUID kept in
-- channel_info for that channel's lifetime. Never attach old chat to a new room.
CREATE TABLE channels(
  instance TEXT PRIMARY KEY CHECK(length(instance)=32),
  server INTEGER NOT NULL, channel INTEGER NOT NULL CHECK(channel>=0),
  nickname TEXT NOT NULL DEFAULT '', avatar TEXT NOT NULL DEFAULT '',
  announcement TEXT NOT NULL DEFAULT '', description TEXT NOT NULL DEFAULT '',
  voice_only INTEGER NOT NULL DEFAULT 0 CHECK(voice_only IN (0,1)),
  profile_revision INTEGER NOT NULL DEFAULT 1,
  revision INTEGER NOT NULL DEFAULT 1
) STRICT;
CREATE INDEX channel_ids ON channels(server,channel);
ALTER TABLE voice_sessions ADD COLUMN instance TEXT REFERENCES channels(instance);
ALTER TABLE voice_sessions ADD COLUMN sequence INTEGER NOT NULL DEFAULT 0;
ALTER TABLE voice_sessions ADD COLUMN can_text INTEGER NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX one_active_channel ON voice_sessions(server,account) WHERE instance IS NOT NULL;
CREATE INDEX channel_presence ON voice_sessions(parent_session,server,instance) WHERE instance IS NOT NULL;

CREATE TABLE messages(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  instance TEXT NOT NULL REFERENCES channels(instance),
  author INTEGER NOT NULL REFERENCES accounts(id),
  nonce TEXT NOT NULL,
  created_at INTEGER NOT NULL, edited_at INTEGER,
  content TEXT CHECK(content IS NULL OR json_valid(content)),
  summary TEXT,
  reply_to INTEGER,
  pinned_at INTEGER, pinned_by INTEGER REFERENCES accounts(id),
  revision INTEGER NOT NULL,
  UNIQUE(instance,author,nonce),
  UNIQUE(instance,id),
  FOREIGN KEY(instance,reply_to) REFERENCES messages(instance,id),
  CHECK((pinned_at IS NULL)=(pinned_by IS NULL)),
  CHECK(content IS NOT NULL OR (summary IS NULL AND pinned_at IS NULL AND reply_to IS NULL))
) STRICT;
CREATE INDEX message_history ON messages(instance,id DESC);
CREATE INDEX message_delta ON messages(instance,revision);
CREATE INDEX message_quotes ON messages(instance,reply_to) WHERE reply_to IS NOT NULL;
CREATE INDEX message_pins ON messages(instance,pinned_at DESC) WHERE pinned_at IS NOT NULL;
CREATE INDEX message_rate ON messages(author,created_at);
ALTER TABLE outbox ADD COLUMN channel_instance TEXT REFERENCES channels(instance);
CREATE INDEX channel_notifications ON outbox(channel_instance,cursor) WHERE channel_instance IS NOT NULL;

-- Default Member can read and send in the channel they are actually in.
-- Only Owner receives the two new capabilities automatically.
UPDATE roles SET permissions=permissions|768 WHERE id=1 AND protected=1;
UPDATE roles SET permissions=permissions|1572864 WHERE id=2 AND protected=1;
PRAGMA user_version=4;
