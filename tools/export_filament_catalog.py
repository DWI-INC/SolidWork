"""Reads every spool in assets/Filaments/Bambu-lab (one .glb per filament and colour) and writes
assets/Filaments/catalog.json: product line, colour name and code, colours (two for gradient
and multi-colour filament), finish and filament diameter. The spool geometry, which they all
share, is converted once by tools/export_print_assets.sh (Spool_Shell.swm, Spool_Filament.swm).

    python3 tools/export_filament_catalog.py
"""
import glob
import json
import os
import struct

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets", "Filaments")


def gltf(path):
    data = open(path, "rb").read()
    n = struct.unpack_from("<I", data, 12)[0]
    return json.loads(data[20:20 + n])


out = []
for path in sorted(glob.glob(os.path.join(ROOT, "Bambu-lab", "*", "*.glb"))):
    j = gltf(path)
    root = j["nodes"][j["scenes"][j.get("scene", 0)]["nodes"][0]]
    ex = root["extras"]
    fil = next(m for m in j["materials"] if m["name"].startswith("FIL_"))
    pbr = fil.get("pbrMetallicRoughness", {})
    exts = fil.get("extensions", {})
    hexes = [h.strip() for h in fil.get("extras", {}).get("Source_hex", "#808080").split(",") if h.strip()]
    out.append({
        "id": ex["variant_id"],
        "line": ex["material"],
        "color": ex["color_name"],
        "code": ex["color_code"],
        "hex": hexes,
        "metallic": round(pbr.get("metallicFactor", 0.0), 3),
        "roughness": round(pbr.get("roughnessFactor", 0.5), 3),
        "translucent": "KHR_materials_transmission" in exts,
        "textured": "baseColorTexture" in pbr,
        "diameter": ex.get("nominal_filament_diameter_mm", 1.75),
    })
with open(os.path.join(ROOT, "catalog.json"), "w") as f:
    json.dump({"brand": "Bambu Lab", "variants": out}, f, ensure_ascii=False, indent=1)
print("WROTE", len(out), "variants")
