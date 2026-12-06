-- Sign in with Apple (api/src/apple.ts): the refresh token Apple hands for an authorization code,
-- sealed (AES-GCM, key derived from the .p8), kept only to revoke the app's authorization at Apple
-- when the account is deleted (App Store Review 5.1.1(v)). One per Apple identity.
CREATE TABLE apple_tokens (
  subject TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id),
  client_id TEXT NOT NULL,
  refresh_sealed TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE INDEX apple_tokens_user ON apple_tokens(user_id);
