-- A publish is one immutable document. Reverting publishes another revision.
CREATE TABLE config_revisions(
    revision INTEGER PRIMARY KEY,
    actor INTEGER NOT NULL REFERENCES accounts(id),
    published_at INTEGER NOT NULL,
    -- Revision zero is the built-in empty document, without a database row.
    restored_from INTEGER CHECK(restored_from IS NULL OR (restored_from>=0 AND restored_from<revision)),
    rules TEXT NOT NULL CHECK(json_valid(rules) AND json_type(rules)='array')
) STRICT;
PRAGMA user_version=14;
