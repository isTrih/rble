-- Authoritative visibility index for storage-backed channel attachments.
-- URLs stay in the normalized message. Removing a post removes its grants.
CREATE TABLE message_uploads(
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    upload_id INTEGER NOT NULL REFERENCES upload_intents(id),
    PRIMARY KEY(message_id, upload_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX message_upload_readers ON message_uploads(upload_id, message_id);
PRAGMA user_version=9;
