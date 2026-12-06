#!/bin/bash
# setup-mac.sh — add the print server's printers on a Mac.
# Usage (Terminal):  sudo bash setup-mac.sh
# Download it from the dashboard (PC setup page): the block below is then filled in with this
# office's server and printers.
#
# Printers with a server-side driver: driverless (IPP Everywhere) to the CUPS server; fallback
# Generic PostScript. "Windows-only" printers (raw on the server, e.g. Ricoh DDST) need the
# vendor's own Mac driver installed first (VENDOR_QUEUES: "QUEUE|PPD file pattern"); without it
# they are skipped.
set -u

# @@SITE-BEGIN (filled in by the dashboard download)
SERVER="printsrv.local"
SERVER_IP=""
QUEUES=()
VENDOR_QUEUES=()
DEFAULT=""
# @@SITE-END

GENERIC_PPD="/System/Library/Frameworks/ApplicationServices.framework/Versions/A/Frameworks/PrintCore.framework/Versions/A/Resources/Generic.ppd"
LOG="/Library/Logs/printsrv-setup.log"

[[ $EUID -eq 0 ]] || { echo "Run with: sudo bash $0"; exit 1; }
exec > >(tee -a "$LOG") 2>&1
echo "=== $(date) setup-mac.sh"

ok()   { echo "  OK    $*"; }
fail() { echo "  FAIL  $*"; FAILS=$((FAILS + 1)); }
FAILS=0

if ((${#QUEUES[@]} + ${#VENDOR_QUEUES[@]} == 0)); then
  echo "  No printer list in this script. Download it from the dashboard: https://<server>:8631/pc-setup"
  exit 1
fi

# --- find the server ---------------------------------------------------------
HOST=$SERVER
if ! nc -z -G 3 "$SERVER" 631 >/dev/null 2>&1; then
  echo "  '$SERVER' not reachable, trying ${SERVER_IP:-?} ..."
  if [[ -n $SERVER_IP ]] && nc -z -G 3 "$SERVER_IP" 631 >/dev/null 2>&1; then HOST=$SERVER_IP
  else echo "  FAIL  print server not reachable"; exit 1; fi
fi
ok "server: $HOST"

# --- printers with a driver on the server ---------------------------------------
# ${arr[@]+...}: macOS bash 3.2 with set -u treats an empty array as unbound
for q in ${QUEUES[@]+"${QUEUES[@]}"}; do
  uri="ipp://$HOST:631/printers/$q"
  lpadmin -x "$q" 2>/dev/null
  if lpadmin -p "$q" -E -v "$uri" -m everywhere -D "${q} (print server)" -o printer-is-shared=false 2>/dev/null; then
    ok "$q (driverless)"
  elif lpadmin -p "$q" -E -v "$uri" -P "$GENERIC_PPD" -D "${q} (print server)" -o printer-is-shared=false; then
    ok "$q (Generic PostScript)"
  else
    fail "$q"
  fi
done

# --- Windows-only printers: need the vendor's Mac driver ---------------------------
for entry in ${VENDOR_QUEUES[@]+"${VENDOR_QUEUES[@]}"}; do
  q=${entry%%|*}; pattern=${entry#*|}
  uri="ipp://$HOST:631/printers/$q"
  lpadmin -x "$q" 2>/dev/null
  # shellcheck disable=SC2086
  ppd=$(ls /Library/Printers/PPDs/Contents/Resources/$pattern 2>/dev/null | head -1)
  if [[ -z $ppd ]]; then
    echo "  SKIP  $q: install the printer maker's Mac driver first, then run this script again"
    continue
  fi
  if lpadmin -p "$q" -E -v "$uri" -P "$ppd" -D "${q} (print server)" -o printer-is-shared=false; then
    ok "$q (vendor driver: $(basename "$ppd"))"
  else fail "$q"; fi
done

[[ -n $DEFAULT ]] && lpoptions -d "$DEFAULT" >/dev/null 2>&1 && ok "default printer: $DEFAULT"
echo
if [[ $FAILS == 0 ]]; then echo "SUCCESS - print a test page from System Settings > Printers."
else echo "FINISHED WITH $FAILS PROBLEM(S) - see $LOG"; fi
echo "Note: jobs from this Mac show the Mac login name. If it differs from the office username,"
echo "      ask IT to add it to config/user-aliases.csv on the server."
exit $FAILS
