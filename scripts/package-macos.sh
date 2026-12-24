#!/bin/sh
# Packages SolidWork for macOS in dist/: SolidWork-<version>-macos-<arch>.dmg, a disk image with
# SolidWork.app, a link to /Applications and a background that says to drag one onto the other.
#
#   ./scripts/package-macos.sh                 this Mac's architecture (arm64 or x64)
#   ./scripts/package-macos.sh --universal     one app for Apple Silicon and Intel (lipo), arch "universal"
#   ./scripts/package-macos.sh --arch x64      a given architecture (arm64 or x64); needs that Rust target
#
# Environment:
#   BIN_DIR=<dir>         take the built programs from there instead of building (not with --universal)
#   SIGN_IDENTITY=<id>    codesign identity; default "-" (ad-hoc). Notarisation needs a
#                         "Developer ID Application: …" identity.
#   APPLE_ID, TEAM_ID, APP_PASSWORD
#                         when all three are set, the image is sent to Apple's notary service
#                         (xcrun notarytool) and the ticket is stapled to it. APP_PASSWORD is an
#                         app-specific password from appleid.apple.com.
#   NO_LAYOUT=1           skip the Finder window layout (icon positions, background); the image then
#                         opens as a plain window. Set it on machines without a logged-in Finder.
#
# Nothing is installed; the app is only built in the project root (scripts/bundle.sh) and copied
# into the image.
set -e
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
case "$(uname -m)" in arm64) ARCH=arm64 ;; *) ARCH=x64 ;; esac
while [ $# -gt 0 ]; do
  case "$1" in
    --universal) ARCH=universal ;;
    --arch) shift; ARCH=$1 ;;
    -h|--help) sed -n '2,/^set -e/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done
case "$ARCH" in
  arm64) TRIPLE=aarch64-apple-darwin ;;
  x64) TRIPLE=x86_64-apple-darwin ;;
  universal) TRIPLE= ;;
  *) echo "unknown architecture: $ARCH (arm64, x64 or universal)" >&2; exit 2 ;;
esac
SIGN_IDENTITY=${SIGN_IDENTITY:--}
NOTARISE=
if [ -n "$APPLE_ID" ] && [ -n "$TEAM_ID" ] && [ -n "$APP_PASSWORD" ]; then
  NOTARISE=1
  if [ "$SIGN_IDENTITY" = "-" ]; then
    echo "Notarisation needs a Developer ID signature: set SIGN_IDENTITY=\"Developer ID Application: …\"" >&2
    exit 1
  fi
fi
HOST_TRIPLE=$(rustc -vV | sed -n 's/^host: //p')
OUT=dist
WORK=target/dmg
NAME="SolidWork-$VERSION-macos-$ARCH"
VOLNAME="SolidWork $VERSION"
mkdir -p "$OUT"
rm -rf "$WORK"; mkdir -p "$WORK"

# ---- programs
if [ "$ARCH" = universal ]; then
  [ -z "$BIN_DIR" ] || { echo "BIN_DIR does not go with --universal" >&2; exit 2; }
  for t in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target list --installed 2>/dev/null | grep -qx "$t" || rustup target add "$t"
    cargo build --release --target "$t"
  done
  BIN_DIR=target/universal-apple-darwin/release
  mkdir -p "$BIN_DIR"
  for b in solidwork solidwork-mcp; do
    lipo -create -output "$BIN_DIR/$b" "target/aarch64-apple-darwin/release/$b" "target/x86_64-apple-darwin/release/$b"
  done
  # make_icon only draws the icons, so the one for this Mac is enough
  ICON_TOOL=target/$HOST_TRIPLE/release/make_icon
elif [ -z "$BIN_DIR" ]; then
  if [ "$TRIPLE" = "$HOST_TRIPLE" ]; then
    cargo build --release
    BIN_DIR=target/release
  else
    rustup target list --installed 2>/dev/null | grep -qx "$TRIPLE" || rustup target add "$TRIPLE"
    cargo build --release --target "$TRIPLE"
    cargo build --release --bin make_icon
    BIN_DIR=target/$TRIPLE/release
    ICON_TOOL=target/release/make_icon
  fi
fi
export BIN_DIR ICON_TOOL
echo "Architectures: $(lipo -archs "$BIN_DIR/solidwork")"

# ---- app bundle, signed
./scripts/bundle.sh
# Signed as a clean copy in target/: in a project folder synced to iCloud the file provider
# keeps Finder info on the bundle, which codesign refuses ("… or similar detritus not allowed")
APP=$WORK/SolidWork.app
ditto --norsrc --noextattr --noacl SolidWork.app "$APP"
xattr -cr "$APP"
if [ "$SIGN_IDENTITY" = "-" ]; then
  codesign --force --deep --sign - "$APP"
else
  # hardened runtime and a secure timestamp: both required by the notary service. The hardened
  # runtime blocks USB cameras (Maschinenkameras) and the microphone (Zusammenarbeit) unless the app
  # is entitled to them.
  codesign --force --deep --options runtime --timestamp --entitlements packaging/macos/entitlements.plist --sign "$SIGN_IDENTITY" "$APP"
fi
codesign --verify --deep --strict "$APP"

# ---- background (drawn in packaging/macos/dmg-background.svg), 1x and 2x in one TIFF
BG=packaging/macos/dmg-background.svg
sips -s format png -z 400 660 "$BG" --out "$WORK/bg.png" >/dev/null
sips -s format png -z 800 1320 "$BG" --out "$WORK/bg@2x.png" >/dev/null
tiffutil -cathidpicheck "$WORK/bg.png" "$WORK/bg@2x.png" -out "$WORK/background.tiff" 2>/dev/null

# ---- image contents
STAGE=$WORK/stage
mkdir -p "$STAGE/.background"
ditto "$APP" "$STAGE/SolidWork.app"
ln -s /Applications "$STAGE/Applications"
cp "$WORK/background.tiff" "$STAGE/.background/background.tiff"

# a writable image first, so Finder can store the window layout in it
RW=$WORK/rw.dmg
SIZE_MB=$(( $(du -sm "$STAGE" | cut -f1) + 40 ))
hdiutil create -quiet -volname "$VOLNAME" -srcfolder "$STAGE" -fs HFS+ -format UDRW -size "${SIZE_MB}m" -ov "$RW"
if [ -z "$NO_LAYOUT" ]; then
  # another image of the same name would take this name in /Volumes
  [ ! -d "/Volumes/$VOLNAME" ] || { echo "/Volumes/$VOLNAME is already mounted; eject it first" >&2; exit 1; }
  MOUNT="/Volumes/$VOLNAME"
  hdiutil attach -quiet -readwrite -noverify -noautoopen -mountpoint "$MOUNT" "$RW"
  if osascript <<APPLESCRIPT
tell application "Finder"
  tell disk "$VOLNAME"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    set the bounds of container window to {200, 120, 860, 548}
    set opts to the icon view options of container window
    set arrangement of opts to not arranged
    set icon size of opts to 112
    set text size of opts to 13
    set background picture of opts to file ".background:background.tiff"
    set position of item "SolidWork.app" of container window to {170, 190}
    set position of item "Applications" of container window to {490, 190}
    update without registering applications
    delay 1
    close
  end tell
end tell
APPLESCRIPT
  then
    :
  else
    echo "warning: Finder did not set the window layout (allow Automation for this terminal, or set NO_LAYOUT=1)" >&2
  fi
  chmod -Rf go-w "$MOUNT" 2>/dev/null || true
  sync
  hdiutil detach -quiet "$MOUNT" || { sleep 2; hdiutil detach -quiet -force "$MOUNT"; }
fi

# ---- compressed, read-only image
DMG=$OUT/$NAME.dmg
rm -f "$DMG"
hdiutil convert -quiet "$RW" -format UDZO -imagekey zlib-level=9 -o "$DMG"
codesign --force --sign "$SIGN_IDENTITY" "$DMG"

# ---- optional notarisation
if [ -n "$NOTARISE" ]; then
  xcrun notarytool submit "$DMG" --apple-id "$APPLE_ID" --team-id "$TEAM_ID" --password "$APP_PASSWORD" --wait
  xcrun stapler staple "$DMG"
  xcrun stapler validate "$DMG"
fi

# the bare programs for the terminal and for MCP clients
TAR="solidwork-$VERSION-macos-$ARCH"
rm -rf "$WORK/$TAR"; mkdir -p "$WORK/$TAR"
cp "$BIN_DIR/solidwork" "$BIN_DIR/solidwork-mcp" README.md "$WORK/$TAR/"
tar -C "$WORK" -czf "$OUT/$TAR.tar.gz" "$TAR"
rm -rf "$WORK"
ls -la "$OUT/$NAME.dmg" "$OUT/$TAR.tar.gz"
