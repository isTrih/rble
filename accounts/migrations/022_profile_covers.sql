-- Personal profile covers are independent of avatars and wearable card frames.
-- Keep immutable asset IDs across re-selection, with only the active one public.
CREATE TABLE personal_covers(
    upload_id INTEGER PRIMARY KEY REFERENCES upload_intents(id),
    account INTEGER NOT NULL REFERENCES accounts(id),
    asset_id INTEGER NOT NULL UNIQUE REFERENCES assets(id),
    selected INTEGER NOT NULL CHECK(selected IN (0,1))
) STRICT;
CREATE UNIQUE INDEX selected_cover ON personal_covers(account) WHERE selected=1;
PRAGMA user_version=22;
