#!/usr/bin/env bash
# register-drivers.sh — register Windows drivers copied by windows/export-drivers.ps1 and bind
# them to the printers (windows_driver in config/printers.yaml).
#
# Reads /var/lib/samba/printers/vcl-manifests/*.txt (one "adddriver" spec per file).
# Uses a temporary Samba print-admin account with a random password, deleted at the end,
# so no password has to be typed.
#
# Usage: sudo ./server/register-drivers.sh [--no-bind | --bind-only]
#   --no-bind    only register new uploads (dashboard: "Register uploaded drivers")
#   --bind-only  only bind already registered drivers to the printers (after "Add printer")
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/common.sh"
require_root

BIND=1; REGISTER=1
case "${1:-}" in --no-bind) BIND=0 ;; --bind-only) REGISTER=0 ;; esac
PRINTDOLLAR=/var/lib/samba/printers
MANIFESTS=$PRINTDOLLAR/vcl-manifests
shopt -s nullglob
files=("$MANIFESTS"/*.txt)
[[ $REGISTER == 0 ]] || ((${#files[@]})) || die "No uploaded Windows drivers yet. Not needed for 'Windows built-in driver (IPP Class Driver)'. For a vendor driver: on a Windows PC with that driver installed, run the driver upload tool (Add printer page) first, then click Register uploaded drivers. (Looked in $MANIFESTS)"

# --- temporary admin account ------------------------------------------------
TMPUSER=vcl-drvsetup
TMPPASS=$(openssl rand -base64 24)
AUTH=$(mktemp); chmod 600 "$AUTH"
cleanup() {
  rm -f "$AUTH"
  pdbedit -L -u "$TMPUSER" >/dev/null 2>&1 && smbpasswd -x "$TMPUSER" >/dev/null 2>&1
  id "$TMPUSER" >/dev/null 2>&1 && userdel "$TMPUSER" >/dev/null 2>&1
  true
}
trap cleanup EXIT
id "$TMPUSER" >/dev/null 2>&1 || useradd -M -N -g printadmin -d /nonexistent -s /usr/sbin/nologin -c "temporary driver setup" "$TMPUSER"
printf '%s\n%s\n' "$TMPPASS" "$TMPPASS" | smbpasswd -s -a "$TMPUSER" >/dev/null
net sam rights grant "$TMPUSER" SePrintOperatorPrivilege >/dev/null
printf 'username = %s\npassword = %s\n' "$TMPUSER" "$TMPPASS" > "$AUTH"
unset TMPPASS

rpc() { rpcclient localhost -A "$AUTH" -c "$1" 2>&1; }

# --- register -----------------------------------------------------------------
fail=0
[[ $REGISTER == 1 ]] && step "Registering drivers"
for f in "${files[@]}"; do
  [[ $REGISTER == 1 ]] || break
  spec=$(head -n1 "$f" | tr -d '\r')
  name=${spec%%:*}
  [[ -n $name && $spec == *:*:*:*:*:*:*:* ]] || { warn "bad manifest $f"; fail=1; continue; }
  [[ $spec != *\"* ]] || { warn "quote in manifest $f"; fail=1; continue; }
  # Files still in x64/ are moved by Samba into x64/3/ during adddriver.
  if out=$(rpc "adddriver \"Windows x64\" \"$spec\" 3"); then
    ok "$name"
  else
    warn "$name: $out"; fail=1
  fi
done

# --- bind -----------------------------------------------------------------------
if [[ $BIND == 1 ]]; then
  step "Binding drivers to printers (config/printers.yaml)"
  installed=$(rpc 'enumdrivers 3')
  while IFS=$'\x1f' read -r queue _uri _drv _desc _loc _def _acct windrv _oid _opts <&3; do
    [[ -n $windrv ]] || { warn "$queue: no windows_driver in printers.yaml"; continue; }
    if ! grep -qF "[$windrv]" <<<"$installed"; then
      warn "$queue: driver \"$windrv\" is not registered"; fail=1; continue
    fi
    if out=$(rpc "setdriver \"$queue\" \"$windrv\""); then
      ok "$queue  ->  $windrv"
    else
      warn "$queue: $out"; fail=1
    fi
  done 3< <(python3 "$REPO/server/lib/printers.py" "$CONF_DIR/printers.yaml")
fi

step "Drivers on printsrv"
rpc 'enumdrivers 1' | grep -E 'Driver Name' | sort -u | sed 's/^/  /'
exit $fail
