-- An applied create is the proof that Rble manages this channel. Keep that
-- proof when the operator is erased, without assigning it to a future owner.
CREATE TABLE channel_jobs_v17(
  id INTEGER PRIMARY KEY,
  actor INTEGER REFERENCES accounts(id),
  session_id TEXT NOT NULL,
  instance TEXT NOT NULL CHECK(length(instance)=32),
  action TEXT NOT NULL CHECK(action IN ('create','archive')),
  name TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  dispatched_at INTEGER,
  state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','applied','rejected','expired')),
  CHECK(actor IS NOT NULL OR (action='create' AND state='applied' AND session_id=''))
) STRICT;
INSERT INTO channel_jobs_v17
  SELECT id,actor,session_id,instance,action,name,created_at,dispatched_at,state FROM channel_jobs;
DROP TABLE channel_jobs;
ALTER TABLE channel_jobs_v17 RENAME TO channel_jobs;
CREATE INDEX channel_jobs_waiting ON channel_jobs(id) WHERE state='pending';
CREATE INDEX managed_instances ON channel_jobs(instance,action,state);
PRAGMA user_version=17;
