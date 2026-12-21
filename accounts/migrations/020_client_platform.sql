-- A message keeps its original client even after the session or device expires.
-- Never infer a platform for older messages or reveal which device signed in.
ALTER TABLE messages ADD COLUMN platform TEXT
  CHECK(platform IN ('windows','macos','android','ios','watchos'));

CREATE VIEW session_platforms AS
  SELECT s.id, s.account, d.platform
  FROM sessions s JOIN devices d USING(account,device_id)
  WHERE s.revoked_at IS NULL
    AND d.platform IN ('windows','macos','android','ios','watchos');

PRAGMA user_version=20;
