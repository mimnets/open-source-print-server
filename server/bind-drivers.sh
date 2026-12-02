#!/usr/bin/env bash
# bind-drivers.sh — tell Samba which uploaded Windows driver belongs to which printer.
# Run AFTER the drivers were uploaded to \\printsrv\print$ (docs/windows-drivers.md).
# Driver names come from "windows_driver" in config/printers.yaml.
#
# Usage: sudo ./server/bind-drivers.sh <print-admin-username>
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/common.sh"
require_root

ADMIN=${1:-}
[[ -n $ADMIN ]] || die "Usage: sudo $0 <print-admin-username>"
read -r -s -p "  Samba password of $ADMIN: " PASS </dev/tty; echo
AUTH=$(mktemp); chmod 600 "$AUTH"; trap 'rm -f "$AUTH"' EXIT
printf 'username = %s\npassword = %s\n' "$ADMIN" "$PASS" > "$AUTH"; unset PASS

step "Drivers on the server"
installed=$(rpcclient localhost -A "$AUTH" -c 'enumdrivers 3' 2>&1) || die "rpcclient failed: $installed"
grep -E 'Driver Name' <<<"$installed" | sort -u | sed 's/^/  /' || warn "no drivers uploaded yet"

step "Binding"
fail=0
while IFS=$'\x1f' read -r name _uri _drv _desc _loc _def _acct windrv _oid _opts <&3; do
  if [[ -z $windrv ]]; then warn "$name: no windows_driver in printers.yaml"; continue; fi
  if ! grep -qF "[$windrv]" <<<"$installed"; then
    warn "$name: driver \"$windrv\" is not uploaded (check the exact name above)"; fail=1; continue
  fi
  if out=$(rpcclient localhost -A "$AUTH" -c "setdriver \"$name\" \"$windrv\"" 2>&1); then
    ok "$name  ->  $windrv"
  else
    warn "$name: $out"; fail=1
  fi
done 3< <(python3 "$REPO/server/lib/printers.py" "$CONF_DIR/printers.yaml")
exit $fail
