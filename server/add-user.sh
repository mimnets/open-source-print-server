#!/usr/bin/env bash
# add-user.sh — create a print user: a Linux account that cannot log in + a Samba account.
# Use the person's Windows username and Windows password, so Windows connects automatically.
#
# Usage: sudo ./server/add-user.sh [--full-name "Full Name"] [--printadmin] [--keep-existing] <username>
#   --printadmin     may upload Windows drivers to print$ (for the IT admin only)
#   --keep-existing  if the Samba account already exists, do not ask to reset its password
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/common.sh"

FULL=""; ADMIN=0; KEEP=0; USERNAME=""
while (($#)); do
  case "$1" in
    --full-name) FULL=${2:-}; shift 2 ;;
    --printadmin) ADMIN=1; shift ;;
    --keep-existing) KEEP=1; shift ;;
    -h|--help) sed -n '2,9p' "$0"; exit 0 ;;
    -*) die "Unknown option: $1" ;;
    *) USERNAME=$1; shift ;;
  esac
done

require_root
[[ -n $USERNAME ]] || die "Usage: sudo $0 [--full-name \"Name\"] [--printadmin] <username>"
USERNAME=${USERNAME,,}
valid_username "$USERNAME" || die "'$USERNAME' is not a valid username (a-z, 0-9, . _ -)"
getent group printusers >/dev/null || die "Run server/install.sh first (group printusers missing)"
[[ -n $FULL ]] || FULL=$USERNAME

# 1. Linux account (no home, no shell, no Linux password)
if id "$USERNAME" >/dev/null 2>&1; then
  usermod -aG printusers "$USERNAME"
  ok "Linux user $USERNAME exists"
else
  useradd -M -N -g printusers -d /nonexistent -s /usr/sbin/nologin -c "$FULL" "$USERNAME"
  ok "Linux user $USERNAME created ($FULL)"
fi

# 2. Samba account
if pdbedit -L -u "$USERNAME" >/dev/null 2>&1; then
  if [[ $KEEP == 1 ]]; then
    ok "Samba user $USERNAME exists (kept)"
  elif ask "Samba user $USERNAME exists. Set a new password?"; then
    echo "  Type the Windows password of $USERNAME (twice):"
    smbpasswd "$USERNAME" </dev/tty
  fi
else
  echo "  Type the Windows password of $USERNAME (twice). Nothing is shown while typing."
  smbpasswd -a "$USERNAME" </dev/tty
  ok "Samba user $USERNAME created"
fi
smbpasswd -e "$USERNAME" >/dev/null

# 3. Optional print administrator
if [[ $ADMIN == 1 ]]; then
  usermod -aG printadmin "$USERNAME"
  net sam rights grant "$USERNAME" SePrintOperatorPrivilege >/dev/null
  ok "$USERNAME is a print admin (can upload drivers to print\$)"
fi
