#!/bin/sh
# Builds SolidWork.app (release) in the project root.
#   BIN_DIR=<dir>    take the built programs from there (default: build and use target/release)
#   ICON_TOOL=<file> make_icon program that runs on this machine (default: $BIN_DIR/make_icon)
#   APP=<name.app>   name of the bundle (default: SolidWork.app)
set -e
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
if [ -z "$BIN_DIR" ]; then cargo build --release; BIN_DIR=target/release; fi
ICON_TOOL=${ICON_TOOL:-$BIN_DIR/make_icon}
APP=${APP:-SolidWork.app}
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN_DIR/solidwork" "$APP/Contents/MacOS/solidwork"
# printer, build plate, nozzle and spool models for the 3D-Druck view (made by tools/export_print_assets.sh)
./scripts/runtime-assets.sh "$APP/Contents/Resources/assets"
ICONSET=target/SolidWork.iconset
rm -rf "$ICONSET"; mkdir -p "$ICONSET"
for s in 16 32 64 128 256 512 1024; do "$ICON_TOOL" $s "$ICONSET/tmp_$s.png"; done
cp "$ICONSET/tmp_16.png" "$ICONSET/icon_16x16.png"
cp "$ICONSET/tmp_32.png" "$ICONSET/icon_16x16@2x.png"
cp "$ICONSET/tmp_32.png" "$ICONSET/icon_32x32.png"
cp "$ICONSET/tmp_64.png" "$ICONSET/icon_32x32@2x.png"
cp "$ICONSET/tmp_128.png" "$ICONSET/icon_128x128.png"
cp "$ICONSET/tmp_256.png" "$ICONSET/icon_128x128@2x.png"
cp "$ICONSET/tmp_256.png" "$ICONSET/icon_256x256.png"
cp "$ICONSET/tmp_512.png" "$ICONSET/icon_256x256@2x.png"
cp "$ICONSET/tmp_512.png" "$ICONSET/icon_512x512.png"
cp "$ICONSET/tmp_1024.png" "$ICONSET/icon_512x512@2x.png"
rm "$ICONSET"/tmp_*.png
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/SolidWork.icns"
# document icons, one per file type (made by scripts/file-icons.sh from assets/Icons/File-Extensions)
FT=assets/Icons/File-Extensions
DOCTYPES=""; UTIS=""
while IFS="$(printf '\t')" read -r ext role progid mime name_en name_de; do
  case "$ext" in ''|'#'*) continue;; esac
  [ "$role" = "-" ] && continue   # not opened by SolidWork yet
  cp "$FT/icns/$ext.icns" "$APP/Contents/Resources/doc-$ext.icns"
  rank=""; [ "$role" = "Viewer" ] && rank="
    <key>LSHandlerRank</key><string>Alternate</string>"
  uti=""
  if [ "$role" = "Editor" ]; then
    # SolidWork's own types get a real type identifier with the icon (else macOS makes a dyn.* type)
    uti="
    <key>LSItemContentTypes</key><array><string>io.github.dwi-inc.solidwork.$ext</string></array>"
    UTIS="$UTIS<dict>
    <key>UTTypeIdentifier</key><string>io.github.dwi-inc.solidwork.$ext</string>
    <key>UTTypeDescription</key><string>$name_en</string>
    <key>UTTypeIconFile</key><string>doc-$ext.icns</string>
    <key>UTTypeConformsTo</key><array><string>public.data</string><string>public.content</string></array>
    <key>UTTypeTagSpecification</key><dict><key>public.filename-extension</key><array><string>$ext</string></array></dict>
  </dict>"
  fi
  DOCTYPES="$DOCTYPES<dict>
    <key>CFBundleTypeName</key><string>$name_en</string>
    <key>CFBundleTypeIconFile</key><string>doc-$ext.icns</string>
    <key>CFBundleTypeExtensions</key><array><string>$ext</string></array>
    <key>CFBundleTypeRole</key><string>$role</string>$rank$uti
  </dict>"
done < "$FT/types.tsv"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>SolidWork</string>
  <key>CFBundleDisplayName</key><string>SolidWork</string>
  <key>CFBundleIdentifier</key><string>io.github.dwi-inc.solidwork</string>
  <key>CFBundleVersion</key><string>${VERSION%%-*}</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleExecutable</key><string>solidwork</string>
  <key>CFBundleIconFile</key><string>SolidWork</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>SolidWork verwendet das Mikrofon nur für Gespräche in einer Zusammenarbeit und nur, wenn du es dort einschaltest. Es wird nichts aufgezeichnet.</string>
  <key>NSCameraUsageDescription</key><string>SolidWork zeigt das Bild einer USB-Kamera, die du als Maschinenkamera einrichtest. Es bleibt auf diesem Mac.</string>
  <key>NSLocalNetworkUsageDescription</key><string>SolidWork sucht und verbindet Sitzungen der Zusammenarbeit im lokalen Netzwerk und zeigt die Drucker, Maschinen und Kameras, deren Adresse du einträgst.</string>
  <key>NSBonjourServices</key><array><string>_solidwork._udp</string></array>
  <key>UTExportedTypeDeclarations</key><array>$UTIS</array>
  <key>CFBundleDocumentTypes</key><array>$DOCTYPES</array>
</dict></plist>
PLIST
echo "Built $APP"
