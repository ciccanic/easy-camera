#!/bin/sh
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
APP=easy-camera
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)
OUT="$ROOT/build"
APPDIR="$OUT/${APP}.AppDir"

if [ ! -x "$ROOT/target/release/$APP" ]; then
    echo "Release binary not found; run 'cargo build --release' first." >&2
    exit 1
fi

rm -rf "$APPDIR"
install -Dm755 "$ROOT/target/release/$APP" "$APPDIR/usr/bin/$APP"
install -Dm644 "$ROOT/data/$APP.desktop" "$APPDIR/usr/share/applications/$APP.desktop"
install -Dm644 "$ROOT/data/icons/$APP.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/$APP.svg"
install -Dm644 "$ROOT/data/icons/$APP.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/$APP.png"
install -Dm644 "$ROOT/data/icons/$APP.png" "$APPDIR/$APP.png"
install -Dm644 "$ROOT/LICENSE" "$APPDIR/usr/share/doc/$APP/LICENSE"
if [ -d "$OUT/locale" ]; then
    cp -R "$OUT/locale" "$APPDIR/usr/share/locale"
else
    for po in "$ROOT"/po/*.po; do
        lang=$(basename "$po" .po)
        mkdir -p "$APPDIR/usr/share/locale/$lang/LC_MESSAGES"
        msgfmt --check -o "$APPDIR/usr/share/locale/$lang/LC_MESSAGES/$APP.mo" "$po"
    done
fi
install -Dm755 "$ROOT/packaging/appimage/AppRun" "$APPDIR/AppRun"
ln -sf "usr/share/applications/$APP.desktop" "$APPDIR/$APP.desktop"
ln -sf "usr/share/icons/hicolor/scalable/apps/$APP.svg" "$APPDIR/$APP.svg"
ln -sf "$APP.png" "$APPDIR/.DirIcon"

TOOL=${APPIMAGETOOL:-}
if [ -z "$TOOL" ]; then
    if command -v appimagetool >/dev/null 2>&1; then
        TOOL=appimagetool
    elif [ -x "$OUT/appimagetool" ]; then
        TOOL="$OUT/appimagetool"
    else
        echo "appimagetool not found. Install it or set APPIMAGETOOL=/path/to/appimagetool." >&2
        echo "AppDir prepared at: $APPDIR" >&2
        exit 1
    fi
fi

ARCH=${ARCH:-x86_64}
OUTPUT="$OUT/${APP}-${VERSION}-${ARCH}.AppImage"
ARCH="$ARCH" "$TOOL" "$APPDIR" "$OUTPUT"
chmod +x "$OUTPUT"
echo "Created $OUTPUT"
