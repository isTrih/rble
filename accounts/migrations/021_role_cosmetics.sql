-- A deleted role must never give a later group access to old configuration,
-- extension grants, mentions or override targets.
CREATE TABLE retired_roles(id INTEGER PRIMARY KEY) STRICT;
CREATE TABLE role_cosmetics(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    role INTEGER NOT NULL REFERENCES roles(id),
    cosmetic INTEGER NOT NULL REFERENCES cosmetics(id),
    actor INTEGER NOT NULL REFERENCES accounts(id),
    created_at INTEGER NOT NULL,
    expires_at INTEGER,
    UNIQUE(role,cosmetic)
) STRICT;
-- Individual grants remain the inventory and equipment keys. 'role:<binding>'
-- identifies a dependent grant, 'batch:<role>' an independent distribution.
CREATE INDEX cosmetic_reference ON cosmetic_grants(reference,account)
    WHERE source='admin' AND reference IS NOT NULL AND revoked_at IS NULL;
CREATE VIEW active_role_members(role,account) AS
    SELECT 1,id FROM accounts a WHERE NOT disabled AND NOT EXISTS(SELECT 1 FROM extensions x WHERE x.id=a.id)
    UNION ALL
    SELECT r.role,r.account FROM user_roles r JOIN accounts a ON a.id=r.account
     WHERE r.role<>1 AND NOT a.disabled AND NOT EXISTS(SELECT 1 FROM extensions x WHERE x.id=a.id);
-- Keep the existing loadout order and foreign keys. A title now has the
-- same ordered positions as a badge. Other slots remain exclusive.
CREATE TABLE worn_v21(
    account INTEGER NOT NULL, kind TEXT NOT NULL, position INTEGER NOT NULL CHECK(position BETWEEN 0 AND 15),
    cosmetic INTEGER NOT NULL, grant_id INTEGER NOT NULL, PRIMARY KEY(account,kind,position), UNIQUE(account,cosmetic),
    CHECK(kind IN ('badge','title') OR position=0),
    FOREIGN KEY(cosmetic,kind) REFERENCES cosmetics(id,kind),
    FOREIGN KEY(grant_id,account,cosmetic) REFERENCES cosmetic_grants(id,account,cosmetic)
) STRICT;
INSERT INTO worn_v21 SELECT account,kind,position,cosmetic,grant_id FROM equipped_cosmetics;
DROP TABLE equipped_cosmetics;
ALTER TABLE worn_v21 RENAME TO equipped_cosmetics;
CREATE INDEX equipped_grant ON equipped_cosmetics(grant_id);
PRAGMA user_version=21;
