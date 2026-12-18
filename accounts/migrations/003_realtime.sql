-- A browser cannot set Authorization on a WebSocket handshake. Short-lived
-- subprotocol tickets are single use, origin-bound and cascade with the session.
CREATE TABLE ws_tickets(
  digest TEXT PRIMARY KEY,
  session_id TEXT NOT NULL UNIQUE REFERENCES sessions(id) ON DELETE CASCADE,
  origin TEXT NOT NULL,
  expires_at INTEGER NOT NULL
) STRICT;
CREATE INDEX ws_ticket_expiry ON ws_tickets(expires_at);
ALTER TABLE cosmetic_grants ADD COLUMN expiry_notified_at INTEGER;
CREATE INDEX cosmetic_grant_expiry ON cosmetic_grants(expires_at)
  WHERE expires_at IS NOT NULL AND revoked_at IS NULL AND expiry_notified_at IS NULL;
CREATE INDEX equipped_grant ON equipped_cosmetics(grant_id);
PRAGMA user_version=3;
