CREATE TABLE schema_migrations(
  version INTEGER PRIMARY KEY, checksum TEXT NOT NULL, applied_at INTEGER NOT NULL
) STRICT;
CREATE TABLE accounts(
  id INTEGER PRIMARY KEY CHECK(id BETWEEN 1000000000 AND 1999999999),
  username TEXT NOT NULL, login TEXT NOT NULL UNIQUE,
  nickname TEXT NOT NULL, bio TEXT NOT NULL DEFAULT '',
  level INTEGER NOT NULL DEFAULT 1 CHECK(level>=0),
  xp INTEGER NOT NULL DEFAULT 0 CHECK(xp>=0),
  metadata TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(metadata) AND json_type(metadata)='object'),
  disabled INTEGER NOT NULL DEFAULT 0 CHECK(disabled IN (0,1)),
  auth_revision INTEGER NOT NULL DEFAULT 1 CHECK(auth_revision>0),
  profile_revision INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL, last_login INTEGER
) STRICT;
CREATE TABLE credentials(
  account INTEGER PRIMARY KEY REFERENCES accounts(id), phc TEXT
) STRICT;
CREATE TABLE invites(
  id INTEGER PRIMARY KEY, digest TEXT NOT NULL UNIQUE,
  label TEXT NOT NULL, source TEXT NOT NULL CHECK(source IN ('admin','environment','bootstrap')),
  creator INTEGER REFERENCES accounts(id),
  max_uses INTEGER NOT NULL CHECK(max_uses BETWEEN 1 AND 1000),
  used INTEGER NOT NULL DEFAULT 0 CHECK(used BETWEEN 0 AND max_uses),
  expires_at INTEGER, revoked_at INTEGER, created_at INTEGER NOT NULL
) STRICT;
CREATE TABLE invite_uses(
  account INTEGER PRIMARY KEY REFERENCES accounts(id), invite INTEGER NOT NULL REFERENCES invites(id),
  used_at INTEGER NOT NULL
) STRICT;
CREATE TABLE devices(
  account INTEGER NOT NULL REFERENCES accounts(id), device_id TEXT NOT NULL,
  platform TEXT NOT NULL, app_version TEXT NOT NULL, icon_pack_version INTEGER NOT NULL,
  last_seen INTEGER NOT NULL, PRIMARY KEY(account,device_id)
) STRICT;
CREATE TABLE sessions(
  id TEXT PRIMARY KEY, digest TEXT NOT NULL UNIQUE, account INTEGER NOT NULL,
  device_id TEXT NOT NULL, revision INTEGER NOT NULL, created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL, revoked_at INTEGER,
  FOREIGN KEY(account,device_id) REFERENCES devices(account,device_id)
) STRICT;
CREATE INDEX active_sessions ON sessions(account,expires_at) WHERE revoked_at IS NULL;
CREATE TABLE password_resets(
  account INTEGER PRIMARY KEY REFERENCES accounts(id), digest TEXT NOT NULL UNIQUE, expires_at INTEGER NOT NULL
) STRICT;
CREATE TABLE voice_tickets(
  digest TEXT PRIMARY KEY, session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  server INTEGER NOT NULL, expires_at INTEGER NOT NULL
) STRICT;
CREATE TABLE voice_sessions(
  connection TEXT PRIMARY KEY, server INTEGER NOT NULL, account INTEGER NOT NULL REFERENCES accounts(id),
  parent_session TEXT REFERENCES sessions(id) ON DELETE CASCADE, revision INTEGER NOT NULL,
  joined_at INTEGER, last_seen INTEGER NOT NULL
) STRICT;
CREATE INDEX voice_account ON voice_sessions(account,last_seen);
CREATE TABLE roles(
  id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE,
  priority INTEGER NOT NULL CHECK(priority BETWEEN 0 AND 1000000),
  permissions INTEGER NOT NULL CHECK(permissions>=0),
  protected INTEGER NOT NULL DEFAULT 0,
  metadata TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(metadata) AND json_type(metadata)='object')
) STRICT;
CREATE TABLE user_roles(
  account INTEGER NOT NULL REFERENCES accounts(id), role INTEGER NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
  PRIMARY KEY(account,role)
) STRICT;
CREATE TABLE permission_overrides(
  scope TEXT NOT NULL CHECK(scope IN ('server','group','channel','resource')),
  resource INTEGER NOT NULL CHECK(resource>=0),
  subject TEXT NOT NULL CHECK(subject IN ('role','user')), subject_id INTEGER NOT NULL,
  allow INTEGER NOT NULL CHECK(allow>=0), deny INTEGER NOT NULL CHECK(deny>=0),
  CHECK((allow & deny)=0), PRIMARY KEY(scope,resource,subject,subject_id)
) STRICT;
CREATE TABLE assets(
  id INTEGER PRIMARY KEY, descriptor TEXT NOT NULL CHECK(json_valid(descriptor)),
  revision INTEGER NOT NULL DEFAULT 1, created_at INTEGER NOT NULL
) STRICT;
CREATE TABLE cosmetics(
  id INTEGER PRIMARY KEY, kind TEXT NOT NULL CHECK(kind IN
    ('avatar','avatar_frame','badge','title','chat_bubble','profile_background','ui_background')),
  name TEXT NOT NULL, description TEXT NOT NULL,
  asset_id INTEGER NOT NULL REFERENCES assets(id),
  style TEXT NOT NULL CHECK(json_valid(style) AND json_type(style)='object'),
  sort_order INTEGER NOT NULL DEFAULT 0, active INTEGER NOT NULL DEFAULT 1,
  revision INTEGER NOT NULL DEFAULT 1, UNIQUE(id,kind)
) STRICT;
CREATE TABLE cosmetic_grants(
  id INTEGER PRIMARY KEY, account INTEGER NOT NULL REFERENCES accounts(id),
  cosmetic INTEGER NOT NULL REFERENCES cosmetics(id), source TEXT NOT NULL CHECK(source IN ('admin','level','plugin')),
  reference TEXT, actor INTEGER REFERENCES accounts(id), granted_at INTEGER NOT NULL, expires_at INTEGER, revoked_at INTEGER,
  UNIQUE(id,account,cosmetic)
) STRICT;
CREATE INDEX owned_cosmetics ON cosmetic_grants(account,cosmetic) WHERE revoked_at IS NULL;
CREATE TABLE equipped_cosmetics(
  account INTEGER NOT NULL, kind TEXT NOT NULL, position INTEGER NOT NULL CHECK(position BETWEEN 0 AND 15),
  cosmetic INTEGER NOT NULL, grant_id INTEGER NOT NULL, PRIMARY KEY(account,kind,position), UNIQUE(account,cosmetic),
  CHECK(kind='badge' OR position=0),
  FOREIGN KEY(cosmetic,kind) REFERENCES cosmetics(id,kind),
  FOREIGN KEY(grant_id,account,cosmetic) REFERENCES cosmetic_grants(id,account,cosmetic)
) STRICT;
CREATE TABLE audit_log(
  id INTEGER PRIMARY KEY, at INTEGER NOT NULL, actor INTEGER, action TEXT NOT NULL, target INTEGER,
  request_id TEXT NOT NULL, result TEXT NOT NULL DEFAULT 'ok'
) STRICT;
CREATE TABLE outbox(
  cursor INTEGER PRIMARY KEY AUTOINCREMENT, event_id TEXT NOT NULL UNIQUE, schema_version INTEGER NOT NULL DEFAULT 1,
  type TEXT NOT NULL, occurred_at INTEGER NOT NULL, actor INTEGER,
  aggregate_type TEXT NOT NULL, aggregate_id INTEGER NOT NULL, aggregate_revision INTEGER NOT NULL,
  request_id TEXT NOT NULL, payload TEXT NOT NULL CHECK(json_valid(payload)), recipient INTEGER
) STRICT;
CREATE INDEX outbox_recipient ON outbox(recipient,cursor);
CREATE TABLE consumer_offsets(
  consumer TEXT PRIMARY KEY, cursor INTEGER NOT NULL CHECK(cursor>=0)
) STRICT;
PRAGMA user_version=1;
