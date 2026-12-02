#!/usr/bin/env bash
# apply-printers.sh — create/update the CUPS queues from config/printers.yaml plus the printers
# added on the dashboard (/etc/vcl-printsrv/printers.local.yaml). Called by install.sh and by
# the dashboard helper after "Add printer". Safe to run again.
#
# Usage: sudo ./server/apply-printers.sh [--recreate-queues]
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/common.sh"
require_root
RECREATE=0; [[ ${1:-} == --recreate-queues ]] && RECREATE=1
STATE_DIR=/etc/vcl-printsrv
install -d -m 0755 "$STATE_DIR"

step "Printer queues (config/printers.yaml + dashboard)"
LPINFO_CACHE=$(mktemp); trap 'rm -f "$LPINFO_CACHE"' EXIT
lpinfo -m > "$LPINFO_CACHE" 2>/dev/null || true

resolve_driver() { # "d1|d2|..." -> prints model, or nothing
  local IFS='|' d
  for d in $1; do
    case "$d" in
      raw) echo raw; return ;;
      match:*)
        local words=${d#match:} line
        line=$(python3 - "$LPINFO_CACHE" "$words" <<'PY'
import sys
words = [w.strip().lower() for w in sys.argv[2].split(";") if w.strip()]
for line in open(sys.argv[1], encoding="utf-8", errors="replace"):
    if all(w in line.lower() for w in words):
        print(line.split(" ", 1)[0]); break
PY
)
        [[ -n $line ]] && { echo "$line"; return; } ;;
      *)
        grep -q "^${d} " "$LPINFO_CACHE" && { echo "$d"; return; }
        [[ $d == drv:///sample.drv/* ]] && { echo "$d"; return; } ;;
    esac
  done
}

DEFAULT_QUEUE=""
COUNTERS=$(mktemp)
while IFS=$'\x1f' read -r name uri drivers desc loc is_default acct windrv counter_oid options <&3; do
  [[ -n $counter_oid ]] && printf '%s %s\n' "$name" "$counter_oid" >> "$COUNTERS"
  model=$(resolve_driver "$drivers")
  [[ -n $model ]] || die "$name: none of the drivers found: $drivers"
  device_uri=$uri
  [[ $acct == 1 ]] && device_uri="acct:/$uri"

  if lpstat -p "$name" >/dev/null 2>&1 && [[ $RECREATE == 0 ]]; then
    lpadmin -p "$name" -v "$device_uri" -D "$desc" -L "$loc"
    ok "$name updated  ($device_uri)"
  else
    # "raw" and PPD drivers print a "deprecated" notice on CUPS 2.4; it still works.
    # "everywhere" (driverless) asks the printer itself, so create it with the real URI first.
    create_uri=$device_uri; [[ $model == everywhere ]] && create_uri=$uri
    if ! out=$(lpadmin -p "$name" -E -v "$create_uri" -m "$model" -D "$desc" -L "$loc" 2>&1); then
      die "$name: lpadmin failed: $out"
    fi
    [[ $create_uri != "$device_uri" ]] && lpadmin -p "$name" -v "$device_uri"
    ok "$name created  ($device_uri, driver: $model)"
  fi
  lpadmin -p "$name" -o printer-is-shared=true -o printer-error-policy=retry-job
  if [[ -n $options && $model != raw ]]; then
    opt_args=(); for kv in $options; do opt_args+=(-o "$kv"); done
    lpadmin -p "$name" "${opt_args[@]}" && ok "$name defaults: $options"
  fi
  cupsenable "$name"; cupsaccept "$name"
  [[ $is_default == 1 ]] && DEFAULT_QUEUE=$name
done 3< <(python3 "$REPO/server/lib/printers.py" "$CONF_DIR/printers.yaml")
[[ -n $DEFAULT_QUEUE ]] && lpadmin -d "$DEFAULT_QUEUE" && ok "default queue: $DEFAULT_QUEUE"
# Per-queue SNMP counter, read by the acct backend and the dashboard
{ echo "# queue counter-oid  (generated from config/printers.yaml)"; cat "$COUNTERS"; } > "$STATE_DIR/counters.conf"
chmod 0644 "$STATE_DIR/counters.conf"; rm -f "$COUNTERS"
ok "printer-only page counters: $(grep -vc '^#' "$STATE_DIR/counters.conf" || true)"
