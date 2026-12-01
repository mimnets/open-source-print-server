#!/usr/bin/env bash
# package-for-office.sh — make a clean copy of this project for another office.
#
# Leaves out everything that belongs to this office: config/*.conf|yaml|csv (server, printers,
# staff list), windows/drivers.csv paths, docs/HANDOFF.md and the office README. The other
# office gets config/examples/ (install.sh turns them into their config on the first run) and
# docs/INSTALL.md as README.md.
#
# Usage (in the repo folder, Git Bash or Linux):  tools/package-for-office.sh [output-dir]
# Output: printsrv-<date>-<commit>.tar.gz
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

[[ -z $(git status --porcelain) ]] || { echo "Commit your changes first (git status is not clean)."; exit 1; }
OUT_DIR=${1:-.}
NAME="printsrv-$(date +%Y%m%d)-$(git rev-parse --short HEAD)"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

git archive --prefix="$NAME/" HEAD | tar -x -C "$TMP"
P="$TMP/$NAME"

# This office's data out
rm -f "$P"/config/server.conf "$P"/config/printers.yaml "$P"/config/users.csv "$P"/config/user-aliases.csv
rm -f "$P"/docs/HANDOFF.md "$P"/docs/VCL-SETUP.md "$P"/README.md
printf 'driver_name,inf_path\r\n# EXAMPLE Printer Driver Name,C:\\Drivers\\Example\\x64\\example.inf\r\n' > "$P/windows/drivers.csv"
mv "$P/docs/INSTALL.md" "$P/README.md"
# The install guide is now the top-level README: fix the links between the guides
sed -i -e 's#](WINDOWS-HOST.md)#](docs/WINDOWS-HOST.md)#g' -e 's#](DOCKER.md)#](docs/DOCKER.md)#g' \
       -e 's#](windows-drivers.md)#](docs/windows-drivers.md)#g' "$P/README.md"
for f in "$P"/docs/*.md; do
  sed -i -e 's#](INSTALL.md)#](../README.md)#g' -e 's#\[INSTALL.md\]#[README (install guide)]#g' "$f"
done

# Safety check: no internal addresses or staff names left behind
if grep -rIl -e '192\.168\.22\.' -e 'vcldata' "$P" | grep -v -e '/docs/windows-drivers.md$' -e '/tools/package-for-office.sh$'; then
  echo "WARNING: the files above still mention this office (192.168.22.x / vcldata). Check them."
fi
# ...and no username from this office's staff list (config/users.csv)
names=$(tail -n +2 config/users.csv | cut -d, -f1 | tr -d '' | grep -v '^#' | grep -v '^$' || true)
for n in $names; do
  hits=$(grep -rIlw -i -e "$n" "$P" || true)
  [[ -n $hits ]] && echo "WARNING: staff username '$n' found in: $hits"
done

# relative output path: Git Bash tar reads "C:" in a path as a remote host
OUT_DIR=$(cd "$OUT_DIR" && pwd)
(cd "$OUT_DIR" && tar -czf "$NAME.tar.gz" -C "$TMP" "$NAME")
echo "Created $OUT_DIR/$NAME.tar.gz"
echo "Give it to the other office together with README.md (= docs/INSTALL.md)."
