#!/usr/bin/env bash
# install.sh — set up printsrv (CUPS + Samba + avahi + accounting + dashboard + firewall).
# Safe to run again: every step checks what is already there.
#
# Usage: sudo ./server/install.sh [--yes] [--recreate-queues] [--skip-firewall]
#   --yes              answer "yes" to all questions (e.g. enabling the firewall)
#   --recreate-queues  re-apply the driver of existing queues (resets their options)
#   --skip-firewall    do not touch ufw
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/common.sh"

RECREATE=0; SKIP_FW=0; ASSUME_YES=0
for arg in "$@"; do
  case "$arg" in
    --yes) ASSUME_YES=1 ;;
    --recreate-queues) RECREATE=1 ;;
    --skip-firewall) SKIP_FW=1 ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) die "Unknown option: $arg" ;;
  esac
done
export ASSUME_YES

require_root

# First run of a fresh copy: create the office's config files from config/examples/ and stop,
# so they are edited before anything is installed. Existing files are never overwritten.
if [[ ! -f $CONF_DIR/server.conf ]]; then
  for f in server.conf printers.yaml users.csv user-aliases.csv; do
    [[ -f $CONF_DIR/$f ]] || install -m 0644 "$CONF_DIR/examples/$f" "$CONF_DIR/$f"
  done
  echo
  echo "  Created the config files for this office in $CONF_DIR:"
  echo "    server.conf     server name, IP, office network, time zone, scan folders  (must edit)"
  echo "    printers.yaml   printers (may stay empty: add them later on the dashboard)"
  echo "    users.csv       staff list (optional)"
  echo "  Edit them, e.g.:  sudo nano $CONF_DIR/server.conf"
  echo "  Then run this script again."
  exit 0
fi
load_conf

# Catch a server.conf that was not edited (or not saved) before anything is changed:
# a wrong LAN_CIDR would make the firewall lock out SSH and the PCs.
step "0/9 Check config ($CONF_DIR/server.conf)"
[[ -n ${SERVER_NAME:-} && -n ${SERVER_IP:-} && -n ${LAN_CIDR:-} ]] \
  || die "SERVER_NAME, SERVER_IP and LAN_CIDR must be set in $CONF_DIR/server.conf"
ip -4 -o addr show | awk '{ split($4, a, "/"); print a[1] }' | grep -qxF "$SERVER_IP" \
  || die "SERVER_IP=$SERVER_IP is not an address of this server (it has: $(ip -4 -o addr show scope global | awk '{print $4}' | xargs)). Edit $CONF_DIR/server.conf"
python3 -c 'import ipaddress, sys; sys.exit(ipaddress.ip_address(sys.argv[1]) not in ipaddress.ip_network(sys.argv[2], strict=False))' \
  "$SERVER_IP" "$LAN_CIDR" 2>/dev/null \
  || die "SERVER_IP=$SERVER_IP is not inside LAN_CIDR=$LAN_CIDR. Edit $CONF_DIR/server.conf"
if [[ "$(hostname -s)" != "$SERVER_NAME" ]]; then
  warn "this server's hostname is '$(hostname -s)' but SERVER_NAME=$SERVER_NAME. Make them the same:"
  warn "  sudo hostnamectl set-hostname $SERVER_NAME   (or set SERVER_NAME=$(hostname -s))"
  ask "Continue anyway?" || die "stopped; fix the name and run again"
fi
ok "SERVER_NAME=$SERVER_NAME  SERVER_IP=$SERVER_IP  LAN_CIDR=$LAN_CIDR  SMB1=${ENABLE_SMB1:-no}"
NETBIOS_NAME="${SERVER_NAME^^}"
STATE_DIR=/etc/vcl-printsrv
DASH_DIR=/opt/vcl-printdash
DASH_CONF_DIR=/etc/vcl-printdash

# ---------------------------------------------------------------------------
step "1/9 Packages"
PKGS=(
  cups cups-bsd cups-client cups-filters cups-ipp-utils
  printer-driver-escpr foomatic-db-compressed-ppds
  samba samba-common-bin smbclient tdb-tools
  avahi-daemon libnss-mdns
  ufw snmp logrotate openssl
  sane-utils sane-airscan img2pdf qpdf
  python3-yaml python3-cups python3-flask python3-werkzeug gunicorn
)
missing=()
for p in "${PKGS[@]}"; do
  dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q "install ok installed" || missing+=("$p")
done
if ((${#missing[@]})); then
  echo "  Installing: ${missing[*]}"
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq
  apt-get install -y -qq "${missing[@]}" >/dev/null
fi
ok "all packages installed"

if [[ -n "${TIMEZONE:-}" && "$(timedatectl show -p Timezone --value)" != "$TIMEZONE" ]]; then
  timedatectl set-timezone "$TIMEZONE"
fi
ok "timezone $(timedatectl show -p Timezone --value)"

install -d -m 0755 "$STATE_DIR"
install -m 0644 "$CONF_DIR/server.conf" "$STATE_DIR/server.conf"

# ---------------------------------------------------------------------------
step "2/9 CUPS settings"
CUPSD=/etc/cups/cupsd.conf
CUPS_FILES=/etc/cups/cups-files.conf
[[ -f $CUPSD.orig-vcl ]] || cp -p "$CUPSD" "$CUPSD.orig-vcl"
[[ -f $CUPS_FILES.orig-vcl ]] || cp -p "$CUPS_FILES" "$CUPS_FILES.orig-vcl"

# CUPS restarts below. That cuts off a page being printed, and a printer can hang on it: wait for it.
printing() { LC_ALL=C lpstat -p 2>/dev/null | grep 'now printing' || true; }
for ((i = 0; i < 120; i++)); do
  busy=$(printing)
  [[ -n $busy ]] || break
  ((i)) || { echo "  Waiting until these prints are finished (10 minutes at most):"; sed 's/^/    /' <<<"$busy"; }
  sleep 5
done
if [[ -n $busy ]]; then
  warn "still printing, maybe a printer is stuck (paper, ink, switched off):"; sed 's/^/    /' <<<"$busy" >&2
  ask "Continue anyway? This print is cut off and starts again." || die "stopped, printing is not touched. Run it again later"
fi

# Remote admin over HTTPS from the LAN, share printers (Bonjour via avahi).
cupsctl --remote-admin --share-printers --no-remote-any --no-user-cancel-any

set_directive() { # file key value  — replace a top-level directive or append it
  local f=$1 k=$2 v=$3
  sed -i "/^${k}[[:space:]]/d" "$f"
  printf '%s %s\n' "$k" "$v" >> "$f"
}
set_directive "$CUPSD" ServerAlias "*"
set_directive "$CUPSD" PreserveJobHistory "${JOB_HISTORY_DAYS}d"
set_directive "$CUPSD" PreserveJobFiles "No"
set_directive "$CUPSD" MaxJobs "0"
# One line per job/page; job name last so it may contain spaces.
set_directive "$CUPSD" PageLogFormat "%p %u %j %T %P %C %{job-originating-host-name} %{media} %{sides} %{job-name}"
set_directive "$CUPS_FILES" PageLog "/var/log/cups/page_log"
set_directive "$CUPS_FILES" MaxLogSize "0"        # logrotate handles rotation (below)
systemctl enable --now cups >/dev/null 2>&1
# cups-browsed auto-adds every printer shared on the LAN (old PaperCut queues, PCs...);
# Samba would then share those too. A print server must only have its own queues.
if systemctl list-unit-files cups-browsed.service >/dev/null 2>&1; then
  systemctl disable --now cups-browsed >/dev/null 2>&1 || true
fi
systemctl restart cups
for q in $(lpstat -v 2>/dev/null | awk '/implicitclass:/ { sub(":", "", $3); print $3 }'); do
  lpadmin -x "$q" && echo "  removed auto-discovered queue $q"
done
ok "CUPS: remote admin https://${SERVER_NAME}:631/admin, sharing on, history ${JOB_HISTORY_DAYS} days"

# ---------------------------------------------------------------------------
step "3/9 Page accounting"
install -m 0700 -o root -g root "$REPO/server/cups/acct" /usr/lib/cups/backend/acct
for f in /var/log/cups/accounting.log /var/log/cups/page_log; do
  [[ -f $f ]] || install -m 0640 -o root -g adm /dev/null "$f"
done
chgrp adm /var/log/cups/accounting.log /var/log/cups/page_log
chmod 0640 /var/log/cups/accounting.log /var/log/cups/page_log

# Ubuntu rotates /var/log/cups/*log daily and keeps 7 — that would delete usage
# history. Limit the stock rule to access/error logs; keep usage logs for 5 years.
STOCK=/etc/logrotate.d/cups-daemon
if [[ -f $STOCK ]] && grep -q '/var/log/cups/\*log' "$STOCK"; then
  cp -p "$STOCK" /etc/cups/logrotate-cups-daemon.orig-vcl 2>/dev/null || true
  sed -i 's#/var/log/cups/\*log#/var/log/cups/access_log /var/log/cups/error_log#' "$STOCK"
fi
# The copy used to be in logrotate.d: logrotate reads every file there and failed on it every night
[[ ! -f $STOCK.orig-vcl ]] || mv "$STOCK.orig-vcl" /etc/cups/logrotate-cups-daemon.orig-vcl
cat > /etc/logrotate.d/vcl-printsrv <<'EOF'
/var/log/cups/page_log /var/log/cups/accounting.log {
    monthly
    rotate 60
    dateext
    compress
    delaycompress
    missingok
    notifempty
    copytruncate
    create 0640 root adm
}
EOF
ok "accounting backend installed; usage logs kept 60 months"

# ---------------------------------------------------------------------------
step "4/9 Printer queues"
# Linux drivers uploaded on the dashboard (Printers > Edit), e.g. after restore.sh on a new server
if [[ -d $STATE_DIR/linux-drivers ]]; then
  python3 -I "$REPO/server/linuxdrivers.py" --reinstall || warn "a stored Linux driver did not install (see above)"
fi
APPLY_ARGS=(); [[ $RECREATE == 1 ]] && APPLY_ARGS+=(--recreate-queues)
"$REPO/server/apply-printers.sh" "${APPLY_ARGS[@]}"

# ---------------------------------------------------------------------------
step "5/9 Groups and folders"
for g in printusers printadmin; do
  getent group "$g" >/dev/null || groupadd --system "$g"
done
ok "groups printusers, printadmin"

install -d -m 1777 /var/spool/samba
install -d -m 2775 -o root -g printadmin /var/lib/samba/printers
for a in x64 W32X86 color; do
  install -d -m 2775 -o root -g printadmin "/var/lib/samba/printers/$a"
done
install -d -m 2775 -o root -g printusers "$SCAN_DIR"
for d in ${SCAN_SUBDIRS:-}; do install -d -m 2775 -o root -g printusers "$SCAN_DIR/$d"; done
# Scan from the PC (dashboard /scan) + copier address book: one folder per print user
# (scan\users\<name>), and the copiers added on the dashboard (Scanners) for SANE.
gid=$(getent group printusers | cut -d: -f3)
python3 -I "$REPO/server/scanadm.py" $(awk -F: -v g="$gid" '$4==g && $3>=1000 {print $1}' /etc/passwd)
install -d -m 0700 /var/lib/vcl-scan
ok "print\$ = /var/lib/samba/printers, scan = $SCAN_DIR${SCAN_SUBDIRS:+ (subfolders: $SCAN_SUBDIRS)}"

if ! id "$SCAN_ACCOUNT" >/dev/null 2>&1; then
  useradd -M -N -g printusers -d /nonexistent -s /usr/sbin/nologin -c "Copier scan account" "$SCAN_ACCOUNT"
  ok "created Linux account '$SCAN_ACCOUNT' (set its Samba password: sudo server/add-user.sh $SCAN_ACCOUNT)"
fi

# ---------------------------------------------------------------------------
step "6/9 Samba"
SMB=/etc/samba/smb.conf
[[ -f $SMB.orig-vcl ]] || cp -p "$SMB" "$SMB.orig-vcl"
SMB1_BLOCK=""
if [[ ${ENABLE_SMB1,,} == yes ]]; then
  SMB1_BLOCK=$'\n   # Old copiers: allow SMB1 + NTLMv1 (security trade-off, see README)\n   server min protocol = NT1\n   ntlm auth = ntlmv1-permitted\n   lanman auth = no\n'
  warn "SMB1 is ENABLED (ENABLE_SMB1=yes)"
fi
tmp=$(mktemp)
NETBIOS_NAME="$NETBIOS_NAME" SCAN_DIR="$SCAN_DIR" SMB1_BLOCK="$SMB1_BLOCK" \
python3 - "$REPO/server/templates/smb.conf.tmpl" "$tmp" <<'PY'
import os, sys
text = open(sys.argv[1], encoding="utf-8").read()
for k in ("NETBIOS_NAME", "SCAN_DIR", "SMB1_BLOCK"):
    text = text.replace("{{" + k + "}}", os.environ[k])
open(sys.argv[2], "w", encoding="utf-8").write(text)
PY
testparm -s "$tmp" >/dev/null 2>&1 || { testparm -s "$tmp"; rm -f "$tmp"; die "smb.conf test failed"; }
install -m 0644 "$tmp" "$SMB"; rm -f "$tmp"
systemctl enable --now smbd nmbd >/dev/null 2>&1
systemctl restart smbd nmbd
ok "Samba: \\\\${SERVER_NAME}\\<printer>, \\\\${SERVER_NAME}\\print\$, \\\\${SERVER_NAME}\\scan"
# Vendor drivers: Samba forgets which driver belongs to a printer when the queue is
# renamed or made again, and Windows then refuses \\server\PRINTER with error 87.
# Link them again on every install/update (needs drivers registered before).
if compgen -G "/var/lib/samba/printers/vcl-manifests/*.txt" >/dev/null; then
  if out=$("$REPO/server/register-drivers.sh" --bind-only 2>&1); then
    grep -E '  ->  ' <<<"$out" | sed -E 's/\x1b\[[0-9;]*m//g; s/^ *(OK)? */  vendor driver: /' || true
  else
    warn "vendor drivers not linked to all printers:"; grep -E 'WARN' <<<"$out" | sed 's/^/  /' || true
  fi
fi

# ---------------------------------------------------------------------------
step "7/9 Avahi (Mac discovery)"
# Give out the IPv4 address only: the firewall rules are for $LAN_CIDR, so a PC that picks the
# server's IPv6 address does not reach it by name
AVAHI=/etc/avahi/avahi-daemon.conf
before=$(cksum < "$AVAHI")
sed -i -E 's/^#?use-ipv6=.*/use-ipv6=no/; s/^#?publish-aaaa-on-ipv4=.*/publish-aaaa-on-ipv4=no/' "$AVAHI"
systemctl enable --now avahi-daemon >/dev/null 2>&1
[[ $before == "$(cksum < "$AVAHI")" ]] || systemctl restart avahi-daemon
ok "avahi: printers announced as ${SERVER_NAME}.local"

# ---------------------------------------------------------------------------
step "8/9 Dashboard"
id printdash >/dev/null 2>&1 || useradd --system -M -d "$DASH_DIR" -s /usr/sbin/nologin -c "Print dashboard" printdash
usermod -aG lpadmin,adm printdash
install -d -m 0755 "$DASH_DIR"
cp -r "$REPO/dashboard/." "$DASH_DIR/"
find "$DASH_DIR" -name '__pycache__' -prune -exec rm -rf {} +
install -d -m 0750 -o root -g printdash "$DASH_CONF_DIR"
install -m 0644 "$CONF_DIR/users.csv" "$DASH_CONF_DIR/users.csv"
install -m 0644 "$CONF_DIR/user-aliases.csv" "$DASH_CONF_DIR/user-aliases.csv"
if [[ ! -f $DASH_CONF_DIR/config.ini ]]; then
  umask 027
  cat > "$DASH_CONF_DIR/config.ini" <<EOF
[dashboard]
secret_key = $(openssl rand -hex 32)
https = true

[users]
# username = password hash  (set with: sudo /opt/vcl-printdash/set-password.sh)
EOF
  chgrp printdash "$DASH_CONF_DIR/config.ini"; chmod 0640 "$DASH_CONF_DIR/config.ini"
  umask 022
fi
# New certificate when there is none, or when SERVER_NAME / SERVER_IP changed since it was made
if [[ -f $DASH_CONF_DIR/tls.crt ]]; then
  san=$(openssl x509 -in "$DASH_CONF_DIR/tls.crt" -noout -ext subjectAltName 2>/dev/null || true)
  if ! grep -q "DNS:${SERVER_NAME}," <<<"$san" || ! grep -q "IP Address:${SERVER_IP}\$" <<<"$san"; then
    mv -f "$DASH_CONF_DIR/tls.crt" "$DASH_CONF_DIR/tls.crt.old"
    mv -f "$DASH_CONF_DIR/tls.key" "$DASH_CONF_DIR/tls.key.old" 2>/dev/null || true
    ok "server name/IP changed: making a new dashboard certificate"
  fi
fi
if [[ ! -f $DASH_CONF_DIR/tls.crt ]]; then
  openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=${SERVER_NAME}" \
    -addext "subjectAltName=DNS:${SERVER_NAME},DNS:${SERVER_NAME}.local,IP:${SERVER_IP}" \
    -keyout "$DASH_CONF_DIR/tls.key" -out "$DASH_CONF_DIR/tls.crt" 2>/dev/null
  chgrp printdash "$DASH_CONF_DIR/tls.key" "$DASH_CONF_DIR/tls.crt"
  chmod 0640 "$DASH_CONF_DIR/tls.key"
fi
sed -e "s/{{PORT}}/${DASHBOARD_PORT}/" -e "s#{{REPO}}#${REPO}#" "$REPO/dashboard/vcl-printdash.service" \
  > /etc/systemd/system/vcl-printdash.service
# Users page: root helper behind a socket that only group printdash may open
install -m 0644 "$REPO/server/systemd/vcl-useradm.socket" /etc/systemd/system/vcl-useradm.socket
sed "s#{{REPO}}#${REPO}#" "$REPO/server/systemd/vcl-useradm@.service" \
  > /etc/systemd/system/vcl-useradm@.service
systemctl daemon-reload
systemctl enable --now vcl-useradm.socket >/dev/null 2>&1
systemctl enable vcl-printdash >/dev/null 2>&1
systemctl restart vcl-printdash
if ! grep -qE '^[a-z]' <(sed -n '/^\[users\]/,$p' "$DASH_CONF_DIR/config.ini" | tail -n +2); then
  warn "No dashboard login yet. Create one: sudo $DASH_DIR/set-password.sh admin"
fi
ok "dashboard: https://${SERVER_NAME}:${DASHBOARD_PORT}/"

# Daily backup
install -d -m 0700 /var/backups/vcl-printsrv
cat > /etc/cron.daily/vcl-printsrv-backup <<EOF
#!/bin/sh
exec "$REPO/server/backup.sh" --quiet
EOF
chmod 0755 /etc/cron.daily/vcl-printsrv-backup
ok "daily backup to /var/backups/vcl-printsrv"
# Vendor drivers: link them again if Samba lost the link (checked every 5 minutes)
printf '%s\n' "*/5 * * * * root /bin/bash $REPO/server/keep-drivers-linked.sh >/dev/null 2>&1" \
  > /etc/cron.d/printsrv-keep-drivers-linked
chmod 0644 /etc/cron.d/printsrv-keep-drivers-linked
ok "vendor driver links checked every 5 minutes"

# ---------------------------------------------------------------------------
step "9/9 Firewall (ufw)"
if [[ $SKIP_FW == 1 ]]; then
  warn "skipped (--skip-firewall)"
else
  ufw allow from "$LAN_CIDR" to any port 22 proto tcp comment 'SSH' >/dev/null
  ufw allow from "$LAN_CIDR" to any port 631 proto tcp comment 'CUPS IPP' >/dev/null
  ufw allow from "$LAN_CIDR" to any port 139,445 proto tcp comment 'Samba' >/dev/null
  ufw allow from "$LAN_CIDR" to any port 137,138 proto udp comment 'NetBIOS' >/dev/null
  ufw allow from "$LAN_CIDR" to any port 5353 proto udp comment 'mDNS/Bonjour' >/dev/null
  ufw allow from "$LAN_CIDR" to any port "$DASHBOARD_PORT" proto tcp comment 'Dashboard' >/dev/null
  ok "rules added for $LAN_CIDR: 22, 631, 139, 445, 137-138/udp, 5353/udp, $DASHBOARD_PORT"
  if ufw status | grep -q "Status: active"; then
    ok "ufw already active"
  elif ask "Turn the firewall ON now? (SSH from $LAN_CIDR stays allowed)"; then
    ufw --force enable >/dev/null && ok "ufw enabled"
  else
    warn "ufw left OFF. Turn on later: sudo ufw enable"
  fi
fi

# ---------------------------------------------------------------------------
step "Summary"
# No printers yet is normal on a new server (they are added on the dashboard): lpstat then
# fails, which must not stop the script here.
if queues=$(lpstat -v 2>/dev/null) && [[ -n $queues ]]; then
  sed 's/^/  /' <<<"$queues"
  echo "  default: $(lpstat -d 2>/dev/null | sed 's/.*: //')"
else
  echo "  no printers yet: add them on the dashboard (Printers -> + Add printer)"
fi
for s in cups smbd nmbd avahi-daemon vcl-printdash; do
  printf '  %-15s %s\n' "$s" "$(systemctl is-active "$s")"
done
cat <<EOF

  Next steps:
    1. Dashboard login:      sudo $DASH_DIR/set-password.sh admin
    2. Print admin account:  sudo $REPO/server/add-user.sh --printadmin <you>
    3. Scanner account:      sudo $REPO/server/add-user.sh $SCAN_ACCOUNT
    4. Users:                sudo $REPO/server/import-users.sh
    5. Windows drivers:      see docs/windows-drivers.md
EOF
