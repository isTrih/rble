-- Enable avatars and chat media once, for the previously locked Member
-- role. File uploads and explicit user/channel denials remain independent.
UPDATE roles SET permissions = permissions | (1 << 11) WHERE id = 1 AND protected = 1;
PRAGMA user_version=18;
