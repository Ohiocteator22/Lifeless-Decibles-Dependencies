#!/usr/bin/env bash
# Local release bundling for Decibles (mirrors build-ide.yml / release.yml).
#
# Usage:
#   bash scripts/dist/bundle.sh [release|debug] [out-dir]
#
# Produces decibles-<target>.tar.gz (posix) or .zip (windows via pwsh not
# needed here — Windows packaging runs bundle.ps1) plus a sha256 checksum
# file. Run from the workspace root.

set -euo pipefail

PROFILE="${1:-release}"
OUT="${2:-dist}"

cd "$(dirname "$0")/../.."   # workspace root
TARGET="${CARGO_BUILD_TARGET:-$(rustc -vV 2>/dev/null | awk '/host:/ {print $2}')}"
BIN="target/${PROFILE}/decibles"

if [ ! -x "$BIN" ] && [ ! -f "${BIN}.exe" ]; then
    echo "building decibles-app ($PROFILE)…"
    cargo build "-p" "decibles-app" "--${PROFILE}"
fi

STAGE="$OUT/stage-decibles"
rm -rf "$STAGE"
mkdir -p "$STAGE"
if [ -f "${BIN}.exe" ]; then
    cp "${BIN}.exe" "$STAGE/decibles.exe"
    ARCHIVE="decibles-${TARGET}.zip"
else
    cp "$BIN" "$STAGE/decibles"
    ARCHIVE="decibles-${TARGET}.tar.gz"
fi
cp README.md "$STAGE/" 2>/dev/null || true
cp LICENSE* "$STAGE/" 2>/dev/null || true

mkdir -p "$OUT"
(
    cd "$STAGE"
    if [[ "$ARCHIVE" == *.zip ]]; then
        # Windows bundles are produced by scripts/dist/bundle.ps1; a zip
        # here would need zip/pwsh — fall back to tar for local checks.
        tar -czf "../${ARCHIVE%.zip}.tar.gz" .
        ARCHIVE="${ARCHIVE%.zip}.tar.gz"
    else
        tar -czf "../$ARCHIVE" .
    fi
)
rm -rf "$STAGE"
( cd "$OUT" && sha256sum "$ARCHIVE" > "$ARCHIVE.sha256" )
echo "bundled $OUT/$ARCHIVE"
