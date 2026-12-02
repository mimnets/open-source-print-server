#!/usr/bin/env bash
# update.sh — get the newest version from git and apply it. One command for updates:
#   sudo /opt/printsrv/server/update.sh
# Your config/ files, printers and users are kept. Extra options go to install.sh (e.g. --yes).
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/lib/common.sh"
require_root

[[ -d $REPO/.git ]] || die "$REPO was not installed with git clone. Update it with a new package (README section 11)."
step "Getting the newest version"
before=$(git -C "$REPO" rev-parse --short HEAD)
git -C "$REPO" pull --ff-only || die "git pull failed. See which files were changed on the server: sudo git -C $REPO status"
after=$(git -C "$REPO" rev-parse --short HEAD)
[[ $before == "$after" ]] && ok "already up to date ($after)" || ok "updated $before -> $after"

exec "$REPO/server/install.sh" "$@"
