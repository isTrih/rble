-- Exact addresses never enter the event bus or general audit log.
CREATE TABLE connection_history(
  id INTEGER PRIMARY KEY, account INTEGER NOT NULL REFERENCES accounts(id),
  at INTEGER NOT NULL, source TEXT NOT NULL CHECK(source IN ('register','login','voice','ws')),
  device_id TEXT, ip TEXT NOT NULL CHECK(length(ip) BETWEEN 2 AND 45),
  region TEXT, database_version TEXT
) STRICT;
CREATE INDEX history_member ON connection_history(account,id DESC);
CREATE INDEX history_retention ON connection_history(at);
UPDATE roles SET permissions=permissions|262144 WHERE id=2 AND protected=1;
PRAGMA user_version=2;
