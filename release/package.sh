#!/usr/bin/env bash
# Packages one release of complier for one platform: the folder an install unpacks.
#
#   release/package.sh TARGET CLI CEL_JAR OUT_DIR
#
# Writes OUT_DIR/complier-TARGET.tar.gz holding complier/{bin/complier, lib/complier-cel.jar,
# lib/fetch-prob.sh, plugin/, packages/, examples/, .claude-plugin/marketplace.json}. The marketplace
# file makes the installed folder a plugin marketplace for both Claude Code and Codex
# (`codex plugin marketplace add ~/.complier`). ProB isn't included: install.sh runs
# lib/fetch-prob.sh, which downloads it from its makers into lib/ProB.
set -euo pipefail
TARGET=$1 CLI=$2 JAR=$3 OUT=$4
HERE=$(cd "$(dirname "$0")/.." && pwd)
STAGE=$(mktemp -d)/complier
mkdir -p "$STAGE/bin" "$STAGE/lib" "$OUT"
cp "$CLI" "$STAGE/bin/complier"
cp "$JAR" "$STAGE/lib/complier-cel.jar"
cp "$HERE/prob/fetch.sh" "$STAGE/lib/fetch-prob.sh"
cp -R "$HERE/plugin" "$HERE/packages" "$HERE/examples" "$HERE/.claude-plugin" "$STAGE/"
cp "$HERE/LICENSE" "$STAGE/"
tar -czf "$OUT/complier-$TARGET.tar.gz" -C "$(dirname "$STAGE")" complier
echo "release/package.sh: wrote $OUT/complier-$TARGET.tar.gz"
