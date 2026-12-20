-- A single-use ticket may request entry into one stable voice room. Bind the
-- handoff to the device connection observed when the ticket was issued.
CREATE TABLE voice_ticket_routes(
    ticket TEXT PRIMARY KEY REFERENCES voice_tickets(digest) ON DELETE CASCADE,
    instance TEXT NOT NULL,
    previous_connection TEXT
) STRICT;

-- A moderator's restriction is independent from native ACLs and self mute.
CREATE TABLE voice_mutes(
    account INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL
) STRICT;
PRAGMA user_version=19;
