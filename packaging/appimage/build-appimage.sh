#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"

BUNDLED=0
OUT_PATH=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --bundled-fonts)
      BUNDLED=1
      shift
      ;;
    *)
      OUT_PATH="$1"
      shift
      ;;
  esac
done

ARCH="${ARCH:-x86_64}"
if [[ -z "$OUT_PATH" ]]; then
  if [[ "$BUNDLED" -eq 1 ]]; then
    OUT_PATH="$ROOT_DIR/target/Marupo-bundled-fonts-${ARCH}.AppImage"
  else
    OUT_PATH="$ROOT_DIR/target/Marupo-${ARCH}.AppImage"
  fi
fi

cd "$ROOT_DIR"

if [[ "$BUNDLED" -eq 1 ]]; then
  echo "Building Marupo (release, bundled-fonts)..."
  cargo build --release --locked --features bundled-fonts
  APPDIR="$ROOT_DIR/target/Marupo-bundled-fonts.AppDir"
else
  echo "Building Marupo (release, standard)..."
  cargo build --release --locked
  APPDIR="$ROOT_DIR/target/Marupo.AppDir"
fi

rm -rf "$APPDIR"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
  "$APPDIR/usr/share/metainfo" \
  "$APPDIR/usr/share/licenses/io.github.negxkuniklo.Marupo"

install -Dm755 target/release/Marupo "$APPDIR/usr/bin/Marupo"
if command -v strip >/dev/null 2>&1; then
  strip "$APPDIR/usr/bin/Marupo" || true
fi

install -Dm644 assets/marupo_icon.png \
  "$APPDIR/usr/share/icons/hicolor/256x256/apps/io.github.negxkuniklo.Marupo.png"
install -Dm644 assets/marupo_icon.png \
  "$APPDIR/io.github.negxkuniklo.Marupo.png"
ln -sf io.github.negxkuniklo.Marupo.png "$APPDIR/.DirIcon"

install -Dm644 packaging/linux/io.github.negxkuniklo.Marupo.desktop \
  "$APPDIR/usr/share/applications/io.github.negxkuniklo.Marupo.desktop"
install -Dm644 packaging/linux/io.github.negxkuniklo.Marupo.desktop \
  "$APPDIR/io.github.negxkuniklo.Marupo.desktop"

install -Dm644 packaging/linux/io.github.negxkuniklo.Marupo.metainfo.xml \
  "$APPDIR/usr/share/metainfo/io.github.negxkuniklo.Marupo.metainfo.xml"
install -Dm644 LICENSE.txt \
  "$APPDIR/usr/share/licenses/io.github.negxkuniklo.Marupo/LICENSE.txt"

cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/Marupo" "$@"
EOF
chmod +x "$APPDIR/AppRun"

APPIMAGETOOL="${APPIMAGETOOL:-}"
if [[ -z "$APPIMAGETOOL" ]]; then
  if command -v appimagetool >/dev/null 2>&1; then
    APPIMAGETOOL="$(command -v appimagetool)"
  else
    APPIMAGETOOL="$ROOT_DIR/target/appimagetool-${ARCH}.AppImage"
    if [[ ! -x "$APPIMAGETOOL" ]]; then
      echo "Downloading appimagetool for ${ARCH}..."
      curl -fSL \
        "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-${ARCH}.AppImage" \
        -o "$APPIMAGETOOL"
      chmod +x "$APPIMAGETOOL"
    fi
  fi
fi

mkdir -p "$(dirname "$OUT_PATH")"
ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" --no-appstream "$APPDIR" "$OUT_PATH"
chmod +x "$OUT_PATH"

echo ""
echo "AppImage created: $OUT_PATH"
