#!/usr/bin/env bash
# Downloads ProB (https://prob.hhu.de, EPL, free) into DEST, default prob/ProB in this checkout, where
# complier finds its probcli. install.sh runs this for an installed release.
#
#   prob/fetch.sh [DEST]
set -euo pipefail
VERSION=1.16.1
HERE=$(cd "$(dirname "$0")" && pwd)
DEST=${1:-$HERE/ProB}
BASE=https://stups.hhu-hosting.de/downloads/prob/tcltk/releases/$VERSION
case "$(uname -s)-$(uname -m)" in
  Darwin-*) ARCHIVE=ProB.macos.zip ;;
  Linux-x86_64) ARCHIVE=ProB.linux64.tar.gz ;;
  *) echo "prob/fetch.sh: ProB has no download for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
curl -fsSL "$BASE/$ARCHIVE" -o "$TMP/$ARCHIVE"
case "$ARCHIVE" in
  *.zip) unzip -q "$TMP/$ARCHIVE" -d "$TMP/x" ;;
  *) mkdir "$TMP/x" && tar -xzf "$TMP/$ARCHIVE" -C "$TMP/x" ;;
esac
SRC=$(dirname "$(find "$TMP/x" -maxdepth 3 -name probcli -type f | head -1)")
rm -rf "$DEST"
mkdir -p "$(dirname "$DEST")"
mv "$SRC" "$DEST"
"$DEST/probcli" -version | sed -n 2p | sed "s|^ *VERSION|$(basename "$0"): ProB|; s|\$| in $DEST|"
