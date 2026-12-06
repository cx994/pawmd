-- The closed beta (docs/design/cloud-security-review.md H3): who may make an account.
-- An entry is an email (lowercase) or "@domain" for every address there (test accounts).
-- Checked only when an account is first made; existing accounts keep working. Managed with
-- cloud/scripts/allowlist.sh (wrangler d1 execute); SIGNUP=open on the api Worker turns it off.
CREATE TABLE allowlist (
  entry TEXT PRIMARY KEY,
  note TEXT NOT NULL DEFAULT '',
  added_at INTEGER NOT NULL
);
