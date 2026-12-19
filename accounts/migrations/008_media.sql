-- Each intent reserves the full group atomically. A pending part is never a
-- usable asset. No origin URL, credential or presigned request is persisted.
CREATE TABLE upload_intents(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner INTEGER NOT NULL REFERENCES accounts(id),
    request TEXT NOT NULL CHECK(json_valid(request) AND json_type(request)='object'),
    bytes INTEGER NOT NULL CHECK(bytes>0),
    staged TEXT NOT NULL UNIQUE,
    destination TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','publishing','confirmed','expired','removed')),
    confirmed_at INTEGER,
    lease_until INTEGER NOT NULL DEFAULT 0,
    attempt INTEGER NOT NULL DEFAULT 0,
    cleanup_after INTEGER,
    CHECK(expires_at>created_at)
) STRICT;
CREATE INDEX upload_quotas ON upload_intents(owner,state,expires_at);
CREATE INDEX upload_frequency ON upload_intents(owner,created_at);
CREATE INDEX upload_expiry ON upload_intents(state,expires_at);
CREATE INDEX upload_cleanup ON upload_intents(cleanup_after) WHERE cleanup_after IS NOT NULL;
CREATE TABLE media_objects(
    upload_id INTEGER NOT NULL REFERENCES upload_intents(id),
    kind TEXT NOT NULL CHECK(kind IN ('primary','thumbnail','poster','animated')),
    object_key TEXT NOT NULL UNIQUE, etag TEXT NOT NULL,
    PRIMARY KEY(upload_id,kind)
) STRICT;
-- Personal uploads are not globally grantable cosmetics. Equipping a gifted
-- avatar temporarily takes precedence over the selected personal picture.
CREATE TABLE personal_avatars(
    upload_id INTEGER PRIMARY KEY REFERENCES upload_intents(id),
    account INTEGER NOT NULL REFERENCES accounts(id),
    asset_id INTEGER NOT NULL UNIQUE REFERENCES assets(id),
    selected INTEGER NOT NULL CHECK(selected IN (0,1))
) STRICT;
CREATE UNIQUE INDEX selected_avatar ON personal_avatars(account) WHERE selected=1;
CREATE TABLE cosmetic_media(
    cosmetic INTEGER NOT NULL REFERENCES cosmetics(id),
    upload_id INTEGER NOT NULL REFERENCES upload_intents(id),
    PRIMARY KEY(cosmetic,upload_id)
) STRICT;
CREATE INDEX cosmetic_sources ON cosmetic_media(upload_id);
UPDATE roles SET permissions=permissions | (1 << 21) WHERE id=2;
PRAGMA user_version=8;
