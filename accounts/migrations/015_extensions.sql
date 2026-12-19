-- A disabled, credential-less author keeps old readers and message FKs intact.
-- No extension can hold a member session, a password or a human role.
CREATE TABLE extensions(
  id INTEGER PRIMARY KEY REFERENCES accounts(id),
  kind TEXT NOT NULL CHECK(kind IN ('bot','wasm')),
  sponsor INTEGER NOT NULL REFERENCES accounts(id),
  name TEXT NOT NULL,
  scope TEXT NOT NULL CHECK(json_valid(scope) AND json_type(scope)='object'),
  enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
  revision INTEGER NOT NULL DEFAULT 1 CHECK(revision>0),
  created_at INTEGER NOT NULL,
  last_used INTEGER, removed_at INTEGER,
  start_cursor INTEGER NOT NULL CHECK(start_cursor>=0),
  token_digest TEXT UNIQUE, expires_at INTEGER,
  CHECK((kind='bot' AND enabled=1)=(token_digest IS NOT NULL AND expires_at IS NOT NULL)),
  CHECK(removed_at IS NULL OR enabled=0)
) STRICT;
CREATE UNIQUE INDEX extension_names ON extensions(name COLLATE NOCASE) WHERE removed_at IS NULL;
CREATE INDEX extension_type ON extensions(kind,enabled);
CREATE TRIGGER no_extension_login BEFORE UPDATE OF disabled,login ON accounts
 WHEN EXISTS(SELECT 1 FROM extensions WHERE id=OLD.id)
 BEGIN SELECT RAISE(ABORT,'extension'); END;
CREATE TRIGGER no_extension_credential BEFORE INSERT ON credentials
 WHEN EXISTS(SELECT 1 FROM extensions WHERE id=NEW.account)
 BEGIN SELECT RAISE(ABORT,'extension'); END;
CREATE TRIGGER no_extension_role BEFORE INSERT ON user_roles
 WHEN EXISTS(SELECT 1 FROM extensions WHERE id=NEW.account)
 BEGIN SELECT RAISE(ABORT,'extension'); END;
CREATE TABLE plugins(
  id INTEGER PRIMARY KEY REFERENCES extensions(id),
  manifest TEXT NOT NULL CHECK(json_valid(manifest) AND json_type(manifest)='object'),
  module BLOB NOT NULL CHECK(length(module) BETWEEN 8 AND 1048576),
  failures INTEGER NOT NULL DEFAULT 0,
  error_code TEXT, error_at INTEGER,
  calls INTEGER NOT NULL DEFAULT 0, last_us INTEGER,
  last_fuel INTEGER,
  state TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(state) AND json_type(state)='object')
) STRICT;
-- Plugin revocation must not remove grants made independently by an admin.
CREATE TABLE plugin_roles(
  plugin INTEGER NOT NULL REFERENCES plugins(id) ON DELETE CASCADE,
  account INTEGER NOT NULL, role INTEGER NOT NULL,
  PRIMARY KEY(account,role),
  FOREIGN KEY(account,role) REFERENCES user_roles(account,role) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE TABLE plugin_errors(
  id INTEGER PRIMARY KEY, plugin INTEGER NOT NULL REFERENCES plugins(id) ON DELETE CASCADE,
  at INTEGER NOT NULL, revision INTEGER NOT NULL, code TEXT NOT NULL
) STRICT;
CREATE INDEX errors_by_plugin ON plugin_errors(plugin,id DESC);
-- Prevent reentrant extensions from consuming their own results or each other's.
CREATE TABLE extension_events(
  cursor INTEGER PRIMARY KEY REFERENCES outbox(cursor) ON DELETE CASCADE,
  source INTEGER NOT NULL REFERENCES extensions(id)
) STRICT;
-- Keep original connection timestamps while projecting only time in the
-- authorized channel. Stale pre-upgrade sessions have no known segment start.
ALTER TABLE voice_sessions ADD COLUMN instance_since INTEGER;
PRAGMA user_version=15;
