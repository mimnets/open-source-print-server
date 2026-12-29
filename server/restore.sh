#!/usr/bin/env bash
# restore.sh — restore a backup made by backup.sh onto a printsrv that ran install.sh.
# OVERWRITES the current CUPS queues, Samba users/passwords, drivers, dashboard config and logs.
#
# Usage: sudo ./server/restore.sh /var/backups/vcl-printsrv/printsrv-YYYYmmdd-HHMM.tar.gz
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/common.sh"
require_root

FILE=${1:-}
[[ -f $FILE ]] || die "Usage: sudo $0 <backup.tar.gz>"
command -v smbd >/dev/null || die "Run server/install.sh first"

echo "  This will REPLACE the current printer, Samba and dashboard settings with:"
echo "    $FILE"
ask "Continue?" || die "cancelled"

step "Safety copy of the current state"
"$REPO/server/backup.sh" /var/backups/vcl-printsrv/before-restore

WORK=$(mktemp -d); trap 'rm -rf "$WORK"' EXIT
tar -xzf "$FILE" -C "$WORK"

step "Linux users"
while IFS=, read -r u full groups <&3; do
  [[ -n $u ]] || continue
  id "$u" >/dev/null 2>&1 || useradd -M -N -g printusers -d /nonexistent -s /usr/sbin/nologin -c "$full" "$u"
  for g in ${groups//:/ }; do getent group "$g" >/dev/null && usermod -aG "$g" "$u"; done
done 3< "$WORK/linux-users.csv"
ok "users re-created"

step "Files"
systemctl stop vcl-printdash smbd nmbd cups
cp -a "$WORK/samba-tdb/var/lib/samba/." /var/lib/samba/
for d in etc/cups etc/samba var/lib/samba/printers etc/vcl-printdash etc/vcl-printsrv var/log/cups var/lib/vcl-printdash; do
  [[ -e $WORK/$d ]] && cp -a "$WORK/$d/." "/$d/"
done
systemctl start cups smbd nmbd vcl-printdash
ok "restored; services restarted"
lpstat -v 2>/dev/null | sed 's/^/  /' || echo "  (no printers)"
