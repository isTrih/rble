-- Local records are announcements of already signed official channels.
-- No signing authority or installer bytes in the community database.
CREATE TABLE release_revisions(
    revision INTEGER PRIMARY KEY,
    channel TEXT NOT NULL CHECK(channel IN ('preview','beta','stable')),
    published_at INTEGER NOT NULL,
    actor INTEGER NOT NULL REFERENCES accounts(id),
    manifest TEXT NOT NULL CHECK(json_valid(manifest) AND json_extract(manifest,'$.channel')=channel),
    digest TEXT NOT NULL UNIQUE CHECK(length(digest)=64),
    signature TEXT NOT NULL CHECK(length(signature)=86)
) STRICT;
CREATE INDEX release_history ON release_revisions(channel,revision DESC);
PRAGMA user_version=16;
