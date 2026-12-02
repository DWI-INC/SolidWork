#!/bin/sh
# Copies what the app reads at run time from assets/ (printer, build plate, nozzle and spool
# models, their pictures and the filament catalogue) to <dest>/: the source models (.blend, .glb)
# stay behind. Used by every package so the 3D-Druck view shows the real printers everywhere.
set -e
cd "$(dirname "$0")/.."
DEST=${1:?usage: runtime-assets.sh <dest>}
(cd assets && find 3d-Printers Build-Plates Nozzles Filaments/Models Filaments/catalog.json \( -name '*_View.jpg' -o -name 'catalog.json' -o -name '*.swm' -o -name '*_top.png' \) 2>/dev/null) | while read -r f; do
  mkdir -p "$DEST/$(dirname "$f")"
  cp "assets/$f" "$DEST/$f"
done
