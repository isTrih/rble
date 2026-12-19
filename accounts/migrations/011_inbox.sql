-- A shared timeline can belong to the public server (1) or to one
-- immutable member pair (0). A native server can never use server zero.
-- The high range also prevents a private key falling back to a voice room.
CREATE UNIQUE INDEX direct_number ON channels(channel) WHERE server=0;
CREATE TABLE direct_pairs(
    instance TEXT PRIMARY KEY REFERENCES channels(instance),
    low INTEGER NOT NULL REFERENCES accounts(id),
    high INTEGER NOT NULL REFERENCES accounts(id),
    opened_by INTEGER NOT NULL REFERENCES accounts(id),
    created_at INTEGER NOT NULL,
    opened_low INTEGER NOT NULL CHECK(opened_low IN (0,1)),
    opened_high INTEGER NOT NULL CHECK(opened_high IN (0,1)),
    CHECK(low<high AND opened_by IN (low,high)),
    UNIQUE(low,high)
) STRICT;
CREATE INDEX direct_high ON direct_pairs(high,low);
CREATE INDEX direct_creation_rate ON direct_pairs(opened_by,created_at);

-- A thread reply is not read merely because the main feed was opened.
CREATE TABLE topic_reads(
    account INTEGER NOT NULL REFERENCES accounts(id),
    instance TEXT NOT NULL,
    topic INTEGER NOT NULL,
    message INTEGER NOT NULL,
    PRIMARY KEY(account,topic),
    FOREIGN KEY(instance,topic) REFERENCES topics(instance,id),
    FOREIGN KEY(instance,message) REFERENCES messages(instance,id)
) STRICT, WITHOUT ROWID;

-- Membership is snapshotted at send time. Query visibility is still checked
-- against the current session, including on reconnect and role removal.
CREATE TABLE message_mentions(
    account INTEGER NOT NULL REFERENCES accounts(id),
    instance TEXT NOT NULL,
    message INTEGER NOT NULL,
    PRIMARY KEY(account,instance,message),
    FOREIGN KEY(instance,message) REFERENCES messages(instance,id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX mentioned_message ON message_mentions(message);
CREATE INDEX role_recipients ON user_roles(role,account);
-- Number replies once. Withdrawing a reply never renumbers later floors.
ALTER TABLE messages ADD COLUMN floor INTEGER CHECK(floor IS NULL OR (floor>=2 AND topic IS NOT NULL));
WITH numbers AS MATERIALIZED (
    SELECT id,1+row_number() OVER(PARTITION BY topic ORDER BY id) AS floor
    FROM messages WHERE topic IS NOT NULL
)
UPDATE messages SET floor=n.floor FROM numbers n WHERE messages.id=n.id;
CREATE UNIQUE INDEX topic_floor ON messages(topic,floor) WHERE topic IS NOT NULL;
PRAGMA user_version=11;
