#!/usr/bin/env bash
# import-users.sh — create every user in config/users.csv (calls add-user.sh for each).
# Asks for each password. Users that already exist are skipped.
#
# Usage: sudo ./server/import-users.sh [path/to/users.csv]
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/common.sh"
require_root

CSV=${1:-$CONF_DIR/users.csv}
[[ -f $CSV ]] || die "Not found: $CSV"

created=0; skipped=0; later=()
while IFS=, read -r user full <&3; do
  user=$(echo "$user" | tr -d '\r[:space:]'); full=$(echo "$full" | tr -d '\r')
  [[ -z $user || $user == username || $user == \#* ]] && continue
  if pdbedit -L -u "$user" >/dev/null 2>&1; then
    skipped=$((skipped + 1)); continue
  fi
  echo
  read -r -p "== $user ($full): set password now? [Y/n/q] " ans </dev/tty
  case "$ans" in
    q|Q) break ;;
    n|N) later+=("$user"); continue ;;
  esac
  "$REPO/server/add-user.sh" --keep-existing --full-name "$full" "$user"
  created=$((created + 1))
done 3< "$CSV"

echo
ok "created $created, already existed $skipped"
((${#later[@]})) && warn "not done yet: ${later[*]}  (run again later)"
exit 0
