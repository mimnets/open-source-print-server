#!/usr/bin/env bash
# publish-public.sh — update the PUBLIC repo (github.com/mimnets/open-source-print-server) from
# this private repo, without any VCL data.
#
# It builds the clean package (tools/package-for-office.sh: no config, staff list, IPs, handoff
# notes; privacy check included), replaces the public repo's files with it and pushes one commit.
# The public repo has its own history; nothing of this repo's history is published.
#
# Usage (in this folder, Git Bash):  tools/publish-public.sh ["commit message"]
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

PUBLIC_URL=https://github.com/mimnets/open-source-print-server.git
MSG=${1:-"Update from $(git rev-parse --short HEAD)"}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# 1. Clean package (stops if git status is not clean)
out=$(tools/package-for-office.sh "$WORK")
echo "$out"
if grep -q WARNING <<<"$out"; then
  echo "Privacy check found something (see above). Nothing was published."; exit 1
fi
PKG=$(ls "$WORK"/printsrv-*.tar.gz)
(cd "$WORK" && tar -xzf "$(basename "$PKG")")
SRC=$(ls -d "$WORK"/printsrv-*/)

# 2. Public repo: clone (or start it when still empty), replace all files
if git clone -q "$PUBLIC_URL" "$WORK/public" 2>/dev/null && [[ -d $WORK/public/.git ]]; then :; else
  mkdir -p "$WORK/public" && git -C "$WORK/public" init -q -b main
  git -C "$WORK/public" remote add origin "$PUBLIC_URL"
fi
find "$WORK/public" -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf {} +
cp -a "$SRC". "$WORK/public/"

# 3. Commit and push
cd "$WORK/public"
git add -A
if git diff --cached --quiet; then echo "Public repo is already up to date."; exit 0; fi
git commit -q -m "$MSG"
git branch -M main
git push -u origin main
echo "Published to $PUBLIC_URL"
