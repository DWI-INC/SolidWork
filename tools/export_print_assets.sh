#!/bin/sh
# Converts assets/3d-Printers and assets/Build-Plates .blend files and the assets/Nozzles .glb
# files into .swm meshes (+ plate textures).
set -e
cd "$(dirname "$0")/.."
for f in assets/3d-Printers/Models/*/*.blend; do
  blender -b "$f" --python tools/export_print_assets.py -- printer "${f%.blend}.swm" 2>&1 | grep -E "WROTE|Error|error" || true
done
for f in assets/Build-Plates/Models/*.blend; do
  blender -b "$f" --python tools/export_print_assets.py -- plate "${f%.blend}.swm" 2>&1 | grep -E "WROTE|TEXTURE|Error|error" || true
done
for f in assets/Nozzles/Models/*.glb; do
  blender -b --python tools/export_print_assets.py -- nozzle "${f%.glb}.swm" "$f" 2>&1 | grep -E "WROTE|Error|error" || true
done
# the spool every filament is shown on, and the catalogue of all filaments and colours
f=$(ls assets/Filaments/Bambu-lab/*/*.glb 2>/dev/null | head -1)
if [ -n "$f" ]; then
  blender -b --python tools/export_print_assets.py -- spool assets/Filaments/Models/Spool_Shell.swm "$f" assets/Filaments/Models/Spool_Filament.swm 2>&1 | grep -E "WROTE|Error|error" || true
  python3 tools/export_filament_catalog.py
fi
