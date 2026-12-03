#!/usr/bin/env bash
# keep-drivers-linked.sh — run by cron every 5 minutes (installed by install.sh).
# Samba forgets a printer's vendor driver when the printer is deleted over the network
# (old printsrv-setup.exe versions did that with a print-admin login) or its queue is
# made again. Windows PCs then fail with error 87 on \\server\PRINTER.
# This checks each printer that should have a driver and links it again only when lost.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/common.sh"
require_root

KEY='HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Print\Printers'
lost=""
while IFS=$'\x1f' read -r queue _uri _drv _desc _loc _def _acct windrv _oid _opts <&3; do
  [[ -n $windrv ]] || continue
  have=$(net registry getvalue "$KEY\\$queue" "Printer Driver" 2>/dev/null | sed -n 's/^Value *= *"\(.*\)"$/\1/p')
  [[ $have == "$windrv" ]] || lost+=" $queue"
done 3< <(python3 "$REPO/server/lib/printers.py" "$CONF_DIR/printers.yaml")

[[ -n $lost ]] || exit 0
logger -t printsrv "vendor driver link lost for:$lost - linking again"
"$REPO/server/register-drivers.sh" --bind-only >/dev/null 2>&1 || logger -t printsrv "re-linking failed, run: sudo $REPO/server/register-drivers.sh --bind-only"
