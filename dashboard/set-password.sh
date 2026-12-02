#!/usr/bin/env bash
# set-password.sh — create a dashboard login or change its password.
# Usage: sudo /opt/vcl-printdash/set-password.sh <username>
#        sudo /opt/vcl-printdash/set-password.sh --delete <username>
set -euo pipefail
CONF=/etc/vcl-printdash/config.ini
[[ $EUID -eq 0 ]] || { echo "Run with sudo"; exit 1; }
[[ -f $CONF ]] || { echo "$CONF missing - run server/install.sh first"; exit 1; }

DELETE=0
[[ ${1:-} == --delete ]] && { DELETE=1; shift; }
USERNAME=${1:-}
[[ $USERNAME =~ ^[A-Za-z0-9_.-]+$ ]] || { echo "Usage: sudo $0 [--delete] <username>"; exit 1; }

if [[ $DELETE == 0 ]]; then
  read -r -s -p "New dashboard password for $USERNAME: " P1; echo
  read -r -s -p "Again: " P2; echo
  [[ $P1 == "$P2" ]] || { echo "Passwords differ"; exit 1; }
  [[ ${#P1} -ge 8 ]] || { echo "Use at least 8 characters"; exit 1; }
fi

DELETE=$DELETE USERNAME=$USERNAME PASSWORD=${P1:-} CONF=$CONF python3 - <<'PY'
import configparser, os
from werkzeug.security import generate_password_hash
path = os.environ["CONF"]
cfg = configparser.ConfigParser()
cfg.read(path)
if not cfg.has_section("users"):
    cfg.add_section("users")
user = os.environ["USERNAME"]
if os.environ["DELETE"] == "1":
    cfg.remove_option("users", user)
    print(f"Removed dashboard login {user}")
else:
    cfg.set("users", user, generate_password_hash(os.environ["PASSWORD"]))
    print(f"Dashboard login {user} saved")
with open(path, "w") as f:
    cfg.write(f)
PY
chgrp printdash "$CONF"; chmod 0640 "$CONF"
