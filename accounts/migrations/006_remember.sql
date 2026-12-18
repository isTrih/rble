-- Optional, rotating device grants. A normal bearer cannot create a grant.
-- The hard deadline is fixed at password sign-in and never moves on renewal.
ALTER TABLE sessions ADD COLUMN resume_digest TEXT;
ALTER TABLE sessions ADD COLUMN resume_until INTEGER;
CREATE UNIQUE INDEX session_resume ON sessions(resume_digest) WHERE resume_digest IS NOT NULL;
CREATE TRIGGER clear_resume_on_revoke AFTER UPDATE OF revoked_at ON sessions
WHEN NEW.revoked_at IS NOT NULL AND NEW.resume_digest IS NOT NULL
BEGIN
  UPDATE sessions SET resume_digest=NULL,resume_until=NULL WHERE id=NEW.id;
END;
PRAGMA user_version=6;
