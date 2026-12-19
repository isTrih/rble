-- Files are projected into channel folders. A file name is a label, never
-- an object key or filesystem path. No item is visible until confirmation.
CREATE TABLE channel_files(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    instance TEXT NOT NULL REFERENCES channels(instance),
    upload_id INTEGER NOT NULL REFERENCES upload_intents(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 180),
    created_at INTEGER NOT NULL,
    UNIQUE(instance,upload_id,name)
) STRICT;
CREATE INDEX files_by_channel ON channel_files(instance,id DESC);
CREATE INDEX files_by_upload ON channel_files(upload_id);
CREATE INDEX own_upload_hash ON upload_intents(
    owner,json_extract(request,'$.primary.sha256'),json_extract(request,'$.purpose')
) WHERE state='confirmed';
UPDATE roles SET permissions=permissions | (1 << 23) WHERE id=2 AND protected=1;
PRAGMA user_version=12;
