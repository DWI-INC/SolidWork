#!/bin/sh
# Packages the Linux release build in dist/: solidwork_<version>_<arch>.deb, solidwork-<version>-1.<arch>.rpm,
# SolidWork-<version>-<arch>.AppImage and solidwork-<version>-linux-<arch>.tar.gz. Run on Linux after
# `cargo build --release` (the release workflow does this on Ubuntu, for x86_64 and aarch64).
# The .rpm needs rpmbuild and the AppImage needs APPIMAGETOOL=<path>; without them they are skipped.
set -e
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# 1.2.0-beta.1 → 1.2.0~beta.1: sorts before 1.2.0 in dpkg and rpm, and rpm allows no '-'
PKGVER=$(echo "$VERSION" | sed 's/-/~/')
ARCH=$(dpkg --print-architecture 2>/dev/null || echo amd64)
MACHINE=$(uname -m)
OUT=dist
PKG="$OUT/solidwork_${VERSION}_${ARCH}"
rm -rf "$OUT"; mkdir -p "$PKG/DEBIAN" "$PKG/usr/bin" "$PKG/usr/share/applications" "$PKG/usr/share/mime/packages" "$PKG/usr/share/doc/solidwork"
install -m 755 target/release/solidwork "$PKG/usr/bin/solidwork"
install -m 755 target/release/solidwork-mcp "$PKG/usr/bin/solidwork-mcp"
for s in 32 64 128 256 512; do
  d="$PKG/usr/share/icons/hicolor/${s}x${s}/apps"; mkdir -p "$d"
  ./target/release/make_icon $s "$d/solidwork.png"
done
# document icons, one per MIME type, named after it (made by scripts/file-icons.sh). Types SolidWork
# shares with the system (model/step, model/stl, ...) get only a hicolor fallback icon and extra globs.
FT=assets/Icons/File-Extensions
TAB=$(printf '\t')
MIMES=""
while IFS="$TAB" read -r ext role progid mime name_en name_de; do
  case "$ext" in ''|'#'*) continue;; esac
  [ "$role" = "-" ] && continue   # not opened by SolidWork yet
  icon=$(echo "$mime" | tr / -)
  for d in "$FT"/png/*; do
    t="$PKG/usr/share/icons/hicolor/$(basename "$d")/mimetypes"; mkdir -p "$t"
    [ -e "$t/$icon.png" ] || install -m 644 "$d/$ext.png" "$t/$icon.png"   # shared type: first row's icon
  done
  case ";$MIMES" in *";$mime;"*) ;; *) MIMES="$MIMES$mime;";; esac
done < "$FT/types.tsv"
# one <mime-type> per type with all its globs; comments and icons only for SolidWork's own types
MIMEXML=$(awk -F"$TAB" '/^#/ || NF < 6 || $2 == "-" { next }
  !($4 in g) { order[++n] = $4; en[$4] = $5; de[$4] = $6 }
  { g[$4] = g[$4] "<glob pattern=\"*." $1 "\"/>" }
  END { for (i = 1; i <= n; i++) { m = order[i]; x = m; gsub("/", "-", x)
    c = (m ~ /^application\/x-/) ? "<comment>" en[m] "</comment><comment xml:lang=\"de\">" de[m] "</comment><icon name=\"" x "\"/>" : ""
    printf "\n  <mime-type type=\"%s\">%s%s</mime-type>", m, c, g[m] } }' "$FT/types.tsv")
install -m 644 README.md "$PKG/usr/share/doc/solidwork/README.md"
./scripts/runtime-assets.sh "$PKG/usr/share/solidwork/assets"
cat > "$PKG/usr/share/applications/solidwork.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=SolidWork
GenericName=Parametric CAD
Comment=Creo-style parametric 3D CAD
Exec=solidwork %f
Icon=solidwork
Terminal=false
Categories=Graphics;3DGraphics;Engineering;
MimeType=$MIMES
DESKTOP
cat > "$PKG/usr/share/mime/packages/solidwork.xml" <<MIME
<?xml version="1.0" encoding="UTF-8"?>
<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">$MIMEXML
</mime-info>
MIME
SIZE=$(du -sk "$PKG/usr" | cut -f1)
cat > "$PKG/DEBIAN/control" <<CONTROL
Package: solidwork
Version: $PKGVER
Section: graphics
Priority: optional
Architecture: $ARCH
Installed-Size: $SIZE
Depends: libc6, libgcc-s1, libgl1, libegl1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, libwayland-client0, libwayland-egl1, libfontconfig1, libasound2
Recommends: xdg-desktop-portal, zenity
Maintainer: SolidWork <noreply@github.com>
Homepage: https://github.com/DWI-INC/SolidWork
Description: Creo-style parametric 3D CAD
 SolidWork is a history-based parametric 3D modeller that follows the PTC Creo
 workflow: sketcher, feature tree, assemblies, drawings, live simulation and
 an MCP server (solidwork-mcp) for AI assistants.
CONTROL
dpkg-deb --build --root-owner-group "$PKG" >/dev/null
TAR="solidwork-${VERSION}-linux-${MACHINE}"
mkdir -p "$OUT/$TAR"
cp target/release/solidwork target/release/solidwork-mcp README.md "$OUT/$TAR/"
cp -R "$PKG/usr/share/solidwork/assets" "$OUT/$TAR/assets"
cp "$PKG/usr/share/applications/solidwork.desktop" "$OUT/$TAR/"
cp "$PKG/usr/share/icons/hicolor/256x256/apps/solidwork.png" "$OUT/$TAR/"
tar -C "$OUT" -czf "$OUT/$TAR.tar.gz" "$TAR"
# .rpm (Fedora, openSUSE, RHEL): the same files, library dependencies found by rpmbuild
if command -v rpmbuild >/dev/null 2>&1; then
  TOP="$PWD/$OUT/rpm"; mkdir -p "$TOP/SPECS"
  cat > "$TOP/SPECS/solidwork.spec" <<SPEC
Name: solidwork
Version: $PKGVER
Release: 1
Summary: Creo-style parametric 3D CAD
License: MIT
URL: https://github.com/DWI-INC/SolidWork
%global debug_package %{nil}
%global __os_install_post %{nil}
%description
SolidWork is a history-based parametric 3D modeller that follows the PTC Creo
workflow: sketcher, feature tree, assemblies, drawings, live simulation and
an MCP server (solidwork-mcp) for AI assistants.
%install
mkdir -p %{buildroot}
cp -a "$PWD/$PKG/usr" %{buildroot}/
%files
/usr/bin/solidwork
/usr/bin/solidwork-mcp
/usr/share/applications/solidwork.desktop
/usr/share/mime/packages/solidwork.xml
/usr/share/icons/hicolor/*/apps/solidwork.png
/usr/share/icons/hicolor/*/mimetypes/*.png
/usr/share/doc/solidwork/README.md
/usr/share/solidwork
SPEC
  rpmbuild --quiet --define "_topdir $TOP" --define "_build_id_links none" -bb "$TOP/SPECS/solidwork.spec"
  cp "$TOP"/RPMS/*/*.rpm "$OUT/"
  rm -rf "$TOP"
fi
# AppImage: one file that runs on any distribution (uses the system's graphics libraries)
if [ -n "$APPIMAGETOOL" ]; then
  DIR="$OUT/SolidWork.AppDir"; mkdir -p "$DIR"
  cp -a "$PKG/usr" "$DIR/"
  cp "$PKG/usr/share/applications/solidwork.desktop" "$DIR/solidwork.desktop"
  cp "$PKG/usr/share/icons/hicolor/256x256/apps/solidwork.png" "$DIR/solidwork.png"
  printf '#!/bin/sh\nHERE=$(dirname "$(readlink -f "$0")")\nexec "$HERE/usr/bin/solidwork" "$@"\n' > "$DIR/AppRun"
  chmod +x "$DIR/AppRun"
  ARCH=$MACHINE "$APPIMAGETOOL" --appimage-extract-and-run "$DIR" "$OUT/SolidWork-${VERSION}-${MACHINE}.AppImage" >/dev/null
  rm -rf "$DIR"
fi
rm -rf "$PKG" "$OUT/$TAR"
ls -la "$OUT"
