-- Accounts, sign-ins and indexes (docs/design/cloud-sync.md §4.1). Files
-- themselves live in R2; heads and commit logs in each library's Durable Object.

CREATE TABLE users (
  id TEXT PRIMARY KEY,
  email TEXT NOT NULL,
  name TEXT NOT NULL DEFAULT '',
  picture TEXT,
  plan TEXT NOT NULL DEFAULT 'beta',
  region TEXT NOT NULL DEFAULT 'global',
  quota_bytes INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  deleted_at INTEGER
);

-- One row per way of signing in; only 'google' for now.
CREATE TABLE identities (
  provider TEXT NOT NULL,
  subject TEXT NOT NULL,
  user_id TEXT NOT NULL REFERENCES users(id),
  email TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (provider, subject)
);
CREATE INDEX identities_user ON identities(user_id);

-- Only the SHA-256 of a token is kept.
CREATE TABLE sessions (
  token_hash TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id),
  kind TEXT NOT NULL,              -- 'app' | 'cli' | 'web'
  device_id TEXT NOT NULL DEFAULT '',
  device_name TEXT NOT NULL DEFAULT '',
  platform TEXT NOT NULL DEFAULT '',
  app_version TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL,
  last_seen INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  revoked_at INTEGER
);
CREATE INDEX sessions_user ON sessions(user_id);

CREATE TABLE libraries (
  id TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id),
  name TEXT NOT NULL,
  format INTEGER NOT NULL,
  enc TEXT NOT NULL DEFAULT 'none',
  region TEXT NOT NULL DEFAULT 'global',
  head TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER,
  bytes INTEGER NOT NULL DEFAULT 0,
  files INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX libraries_user ON libraries(user_id);

-- Every path a commit changed, for a file's history in one query (§5.2).
CREATE TABLE file_versions (
  library_id TEXT NOT NULL,
  path TEXT NOT NULL,
  seq INTEGER NOT NULL,
  commit_sha TEXT NOT NULL,
  sha TEXT,                        -- NULL: removed
  size INTEGER NOT NULL DEFAULT 0,
  time INTEGER NOT NULL,
  device_name TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (library_id, path, seq)
);

-- Account-level events: sign-in, deletion, export, restore. No contents.
CREATE TABLE audit (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id TEXT,
  kind TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '',
  ip_hash TEXT,
  time INTEGER NOT NULL
);
CREATE INDEX audit_user ON audit(user_id, time);
