# Shared helpers for printsrv scripts. Source this file; do not run it.
# shellcheck shell=bash

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CONF_DIR="$REPO/config"

if [[ -t 1 ]]; then
  C_OK=$'\e[32m'; C_WARN=$'\e[33m'; C_ERR=$'\e[31m'; C_HEAD=$'\e[1;36m'; C_END=$'\e[0m'
else
  C_OK=""; C_WARN=""; C_ERR=""; C_HEAD=""; C_END=""
fi

step() { echo; echo "${C_HEAD}==> $*${C_END}"; }
ok()   { echo "  ${C_OK}OK${C_END}   $*"; }
warn() { echo "  ${C_WARN}WARN${C_END} $*" >&2; }
die()  { echo "  ${C_ERR}ERROR${C_END} $*" >&2; exit 1; }

require_root() {
  [[ $EUID -eq 0 ]] || die "Run with sudo: sudo $0 $*"
}

load_conf() {
  # shellcheck source=/dev/null
  source "$CONF_DIR/server.conf"
}

# ask "Question?"  -> returns 0 for yes. ASSUME_YES=1 answers yes automatically.
ask() {
  [[ "${ASSUME_YES:-0}" == 1 ]] && return 0
  local reply=""
  # No terminal (e.g. run over plain ssh): answer "no".
  # The question is written to the terminal itself, so it is never hidden by a redirect.
  if ! { exec 9<>/dev/tty; } 2>/dev/null; then echo "  (no terminal: answering no)"; return 1; fi
  printf '  %s [y/N] ' "$1" >&9
  read -r reply <&9 || reply=""
  exec 9>&-
  [[ "$reply" =~ ^[Yy]$ ]]
}

valid_username() {
  [[ "$1" =~ ^[a-z_][a-z0-9_.-]{0,31}$ ]]
}
