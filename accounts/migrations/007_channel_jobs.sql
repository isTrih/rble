-- The voice database has a single owner. The HTTPS service queues bound,
-- short-lived requests. Only the native bridge can confirm an applied change.
CREATE TABLE channel_jobs(
  id INTEGER PRIMARY KEY,
  actor INTEGER NOT NULL REFERENCES accounts(id),
  session_id TEXT NOT NULL,
  instance TEXT NOT NULL CHECK(length(instance)=32),
  action TEXT NOT NULL CHECK(action IN ('create','archive')),
  name TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  dispatched_at INTEGER,
  state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','applied','rejected','expired'))
) STRICT;
CREATE INDEX channel_jobs_waiting ON channel_jobs(id) WHERE state='pending';
CREATE INDEX managed_instances ON channel_jobs(instance,action,state);

PRAGMA user_version=7;
