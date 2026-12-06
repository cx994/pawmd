-- Restore, deletion, export and garbage collection (docs/design/cloud-sync.md
-- §5.2–5.5). The work itself runs in each account's Durable Object (alarms);
-- an hourly Cron finds what is due.

-- When the account's garbage collection last finished; the Cron nudges accounts it has missed.
ALTER TABLE users ADD COLUMN gc_at INTEGER;
CREATE INDEX users_deleted ON users(deleted_at) WHERE deleted_at IS NOT NULL;
CREATE INDEX users_gc ON users(gc_at);

-- The head's seq, so the index written after a head move never goes back to an older one.
ALTER TABLE libraries ADD COLUMN seq INTEGER NOT NULL DEFAULT 0;
CREATE INDEX libraries_deleted ON libraries(deleted_at) WHERE deleted_at IS NOT NULL;

-- Thinning removes a commit's rows by seq.
CREATE INDEX file_versions_seq ON file_versions(library_id, seq);

-- Data exports: a zip in R2 under exports/<user id>/, downloadable once, for 24 hours.
CREATE TABLE exports (
  id TEXT PRIMARY KEY,
  user_id TEXT NOT NULL,
  status TEXT NOT NULL,            -- 'running' | 'ready' | 'downloaded' | 'expired' | 'failed'
  history INTEGER NOT NULL DEFAULT 0,
  r2_key TEXT NOT NULL,
  token_hash TEXT,                 -- SHA-256 of the current one-time link's token
  bytes INTEGER NOT NULL DEFAULT 0,
  files INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  ready_at INTEGER,
  expires_at INTEGER
);
CREATE INDEX exports_user ON exports(user_id, created_at);
CREATE INDEX exports_expiry ON exports(status, expires_at);
