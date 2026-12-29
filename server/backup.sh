#!/usr/bin/env bash
# backup.sh — save everything needed to rebuild printsrv into one .tar.gz.
# Runs daily from /etc/cron.daily; keeps the newest 30 backups.
#
# Usage: sudo ./server/backup.sh [--quiet] [output-dir]   (default /var/backups/vcl-printsrv)
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/common.sh"
require_root

QUIET=0
[[ ${1:-} == --quiet ]] && { QUIET=1; shift; }
OUT=$(realpath -m "${1:-/var/backups/vcl-printsrv}")
install -d -m 0700 "$OUT"
STAMP=$(date +%Y%m%d-%H%M)
WORK=$(mktemp -d); trap 'rm -rf "$WORK"' EXIT

# Linux print users (so restore can re-create them before the Samba database)
# (members whose primary group is printusers + supplementary members)
PU_GID=$(getent group printusers | cut -d: -f3)
{ getent passwd | awk -F: -v g="$PU_GID" '$4 == g { print $1 }'
  getent group printusers | cut -d: -f4 | tr ',' '\n'; } | sort -u | while read -r u; do
  [[ -n $u ]] && printf '%s,%s,%s\n' "$u" "$(getent passwd "$u" | cut -d: -f5)" "$(id -nG "$u" | tr ' ' ':')"
done > "$WORK/linux-users.csv"

# Samba databases are copied safely while running with tdbbackup
mkdir -p "$WORK/samba-tdb"
for f in /var/lib/samba/private/*.tdb /var/lib/samba/*.tdb; do
  [[ -f $f ]] || continue
  dest="$WORK/samba-tdb${f}"
  mkdir -p "$(dirname "$dest")"
  tdbbackup -s .bak "$f" >/dev/null 2>&1 && mv "$f.bak" "$dest" || cp -p "$f" "$dest"
done

paths=()
cd /   # the globs below are relative to /
for p in etc/cups etc/samba/smb.conf var/lib/samba/printers etc/vcl-printdash etc/vcl-printsrv \
         var/log/cups/page_log* var/log/cups/accounting.log* var/lib/vcl-printdash/backup-jobs.log \
         var/lib/vcl-printdash/pc-updates; do
  [[ -e /$p ]] && paths+=("$p")
done
tar -czf "$OUT/printsrv-$STAMP.tar.gz" -C "$WORK" linux-users.csv samba-tdb -C / "${paths[@]}"
chmod 0600 "$OUT/printsrv-$STAMP.tar.gz"

ls -1t "$OUT"/printsrv-*.tar.gz | tail -n +31 | xargs -r rm -f
[[ $QUIET == 1 ]] || ok "backup: $OUT/printsrv-$STAMP.tar.gz ($(du -h "$OUT/printsrv-$STAMP.tar.gz" | cut -f1))"
[[ $QUIET == 1 ]] || echo "  Copy it off the server too, e.g.: scp youradmin@printsrv:$OUT/printsrv-$STAMP.tar.gz ."
