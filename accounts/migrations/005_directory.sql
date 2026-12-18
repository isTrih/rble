-- A section is presentation data. It must never appear as an addressable room.
ALTER TABLE channels ADD COLUMN native_name TEXT NOT NULL DEFAULT '';
ALTER TABLE channels ADD COLUMN archived INTEGER NOT NULL DEFAULT 0 CHECK(archived IN (0,1));
CREATE TABLE channel_layout(
  server INTEGER PRIMARY KEY,
  revision INTEGER NOT NULL DEFAULT 1,
  default_instance TEXT REFERENCES channels(instance),
  sections TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(sections) AND json_type(sections)='array')
) STRICT;
INSERT INTO channel_layout(server) VALUES(1);
PRAGMA user_version=5;
