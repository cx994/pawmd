#!/bin/zsh
# The closed beta's list (migrations/0003_allowlist.sql) in an environment's D1.
#   cloud/scripts/allowlist.sh <staging|prod> list
#   cloud/scripts/allowlist.sh <staging|prod> add <email | @domain> [note]
#   cloud/scripts/allowlist.sh <staging|prod> remove <email | @domain>
# Removing someone stops new sign-ups only; to stop an account that exists, delete it or sign it out
# everywhere from the account page. Entries are kept lowercase; '@example.com' lets every test account in.
set -e
cd "${0:A:h}/.."
env=$1; cmd=$2; entry=${(L)3}; note=${4:-}
case $env in staging) db=quiet-accounts-staging ;; prod) db=quiet-accounts ;; *) echo "usage: $0 <staging|prod> list|add|remove [entry] [note]" >&2; exit 2 ;; esac
sql() { npx wrangler d1 execute $db -c api/wrangler.jsonc --env $env --remote --command "$1"; }
q() { print -r -- "'${1//\'/\'\'}'"; }
case $cmd in
  list) sql "SELECT entry, note, datetime(added_at / 1000, 'unixepoch') AS added FROM allowlist ORDER BY entry" ;;
  add)
    [[ $entry == ?*@?* || $entry == @?* ]] || { echo "an email or @domain, not '$3'" >&2; exit 2 }
    sql "INSERT INTO allowlist (entry, note, added_at) VALUES ($(q $entry), $(q $note), $(( $(date +%s) * 1000 ))) ON CONFLICT(entry) DO UPDATE SET note = excluded.note" ;;
  remove) sql "DELETE FROM allowlist WHERE entry = $(q $entry)" ;;
  *) echo "usage: $0 <staging|prod> list|add|remove [entry] [note]" >&2; exit 2 ;;
esac
