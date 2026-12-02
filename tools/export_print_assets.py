"""Converts the printer and build-plate .blend files in assets/ into the compact meshes the
3D-Druck view draws (".swm"), and renders a top-down surface texture for every plate.

    blender -b <file.blend> --python tools/export_print_assets.py -- printer|plate <out.swm>
    blender -b --python tools/export_print_assets.py -- nozzle <out.swm> <in.glb>
    blender -b --python tools/export_print_assets.py -- spool <shell.swm> <in.glb> <filament.swm>

Run `tools/export_print_assets.sh` to convert everything.

.swm layout: b"SWM1", u32 json length, json (metadata), then zlib data of vertices
(f32 x,y,z in mm · i8 nx,ny,nz,0 · u8 r,g,b,a — 20 bytes each, three per triangle).
Opaque triangles come first, then `glass` transparent ones. Printer meshes are moved so the
top centre of their own build plate is the origin; that plate is left out so any plate can be
put in its place. Plate meshes have the centre of their top face at the origin."""
import bpy, bmesh, sys, json, struct, zlib, re, os
from mathutils import Vector

argv = sys.argv[sys.argv.index("--") + 1:]
KIND, OUT = argv[0], argv[1]
if KIND in ("nozzle", "spool"):
    # nozzles come as glTF: an empty scene with just the nozzle in it
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.gltf(filepath=argv[2])
dg = bpy.context.evaluated_depsgraph_get()
# nozzles are seen from a few millimetres away: their threads and hex need the detail
MAX_TRIS = {"nozzle": 36000, "spool": 14000}.get(KIND, 6000)


def srgb(c):
    c = max(0.0, min(1.0, c))
    return c * 12.92 if c <= 0.0031308 else 1.055 * c ** (1 / 2.4) - 0.055


def mat_info(m):
    """(rgb in sRGB 0..1, transparent?, metallic 0..1, roughness 0..1, emissive?)"""
    if m is None:
        return (0.6, 0.6, 0.6), False, 0.0, 0.5, False
    col = list(m.diffuse_color[:3])
    glass = False
    metal = float(m.metallic)
    rough = float(m.roughness)
    emit = False
    name = m.name.lower()
    if m.node_tree:
        for n in m.node_tree.nodes:
            if n.type == 'BSDF_PRINCIPLED':
                bc = n.inputs['Base Color']
                if not bc.links:
                    col = list(bc.default_value[:3])
                if not n.inputs['Metallic'].links:
                    metal = n.inputs['Metallic'].default_value
                if not n.inputs['Roughness'].links:
                    rough = n.inputs['Roughness'].default_value
                if n.inputs['Alpha'].links:
                    # a decal cut out by an image (logos): its shape is in the picture, the
                    # mesh alone would be a solid block
                    return None
                tw = n.inputs.get('Transmission Weight')
                if (tw is not None and tw.default_value > 0.4) or n.inputs['Alpha'].default_value < 0.9:
                    glass = True
                es = n.inputs.get('Emission Strength')
                ec = n.inputs.get('Emission Color')
                if es is not None and es.default_value > 0.05 and ec is not None and (ec.links or max(ec.default_value[:3]) > 0.05):
                    emit = True
                    if not ec.links and max(ec.default_value[:3]) > 0.05:
                        col = list(ec.default_value[:3])
            elif n.type == 'BSDF_GLASS':
                glass = True
                rough = n.inputs['Roughness'].default_value
                col = list(n.inputs['Color'].default_value[:3])
            elif n.type == 'EMISSION':
                emit = True
    if re.search(r"glass|acrylic|smoked|transparent|window|clear", name) and not re.search(r"border|frame|edge|hinge|print", name):
        glass = True
    if re.search(r"emissive|led|lcd|screen|display", name) and not re.search(r"bezel|frame|housing", name):
        emit = emit or "emissive" in name
    return tuple(srgb(c) for c in col), glass, max(0.0, min(1.0, metal)), max(0.0, min(1.0, rough)), emit


def skip_object(o):
    if o.type not in ('MESH', 'CURVE', 'FONT', 'SURFACE', 'META'):
        return True
    if o.hide_render or not o.visible_get():
        return True
    if any(re.search(r"studio|camera|light", c.name.lower()) for c in o.users_collection):
        return True
    return bool(re.search(r"backdrop|studio|ground|shadow catcher|cyclorama|sweep", o.name.lower()))


def bbox(o):
    bb = [o.matrix_world @ Vector(c) for c in o.bound_box]
    return Vector([min(v[i] for v in bb) for i in range(3)]), Vector([max(v[i] for v in bb) for i in range(3)])


def find_printer_plate(objs):
    lo_all = min(bbox(o)[0].z for o in objs)
    hi_all = max(bbox(o)[1].z for o in objs)
    best = None
    for o in objs:
        if o.type != 'MESH':
            continue
        lo, hi = bbox(o)
        ex = hi - lo
        n = o.name.lower()
        if ex.x < 0.1 or ex.y < 0.1 or ex.z > 0.004:
            continue
        if not re.search(r"plate|sheet|surface|pei", n):
            continue
        if re.search(r"carriage|mount|endplate|deck|floor|tray|seam|chassis|support|heated|heater|magnetic|backing|insulation|lid|cover|door|top|edge|panel", n):
            continue
        if hi.z > lo_all + (hi_all - lo_all) * 0.6:
            continue
        if best is None or hi.z > bbox(best)[1].z + 1e-4:
            best = o
    return best


def tris_of(o, xf):
    """[(p0,p1,p2), n, rgb, glass]"""
    ev = o.evaluated_get(dg)
    try:
        me = ev.to_mesh()
    except RuntimeError:
        return []
    if me is None:
        return []
    me.calc_loop_triangles()
    tmp = None
    if len(me.loop_triangles) > MAX_TRIS:
        # very dense parts (helical leadscrews, …): thinned out, they only need to read right
        ratio = MAX_TRIS / len(me.loop_triangles)
        tmp = bpy.data.objects.new("swdec", bpy.data.meshes.new_from_object(ev))
        bpy.context.scene.collection.objects.link(tmp)
        mod = tmp.modifiers.new("dec", 'DECIMATE')
        mod.ratio = ratio
        ev.to_mesh_clear()
        dg2 = bpy.context.evaluated_depsgraph_get()
        ev = tmp.evaluated_get(dg2)
        me = ev.to_mesh()
    mw = o.matrix_world
    nm = mw.to_3x3().inverted_safe().transposed()
    me.calc_loop_triangles()
    mats = [mat_info(s.material) for s in o.material_slots] or [mat_info(None)]
    out = []
    try:
        cn = me.corner_normals
    except AttributeError:
        cn = None
    for t in me.loop_triangles:
        ps = [xf(mw @ me.vertices[i].co) for i in t.vertices]
        if cn is not None and len(cn) == len(me.loops):
            # split normals: smooth where the model is smooth, sharp at its edges
            ns = [(nm @ cn[l].vector).normalized() for l in t.loops]
        else:
            ns = [(nm @ t.normal).normalized()] * 3
        mi = mats[min(t.material_index, len(mats) - 1)]
        if mi is not None:
            out.append((ps, ns, mi))
    ev.to_mesh_clear()
    if tmp is not None:
        bpy.data.objects.remove(tmp)
    return out


def write(path, meta, tris):
    """Vertex (20 bytes): f32 xyz · i8 normal xyz · u8 material (metallic 0..127, +128
    emissive) · u8 rgb · u8 roughness."""
    opaque = [t for t in tris if not t[2][1]]
    glass = [t for t in tris if t[2][1]]
    meta["opaque"] = len(opaque)
    meta["glass"] = len(glass)
    buf = bytearray()
    for ps, ns, (col, g, metal, rough, emit) in opaque + glass:
        cb = [max(0, min(255, int(round(c * 255)))) for c in col]
        mb = int(round(metal * 127)) | (128 if emit else 0)
        rb = int(round(rough * 255))
        for p, n in zip(ps, ns):
            nb = [max(-127, min(127, int(round(c * 127)))) for c in n]
            buf += struct.pack("<fffbbbBBBBB", p[0], p[1], p[2], nb[0], nb[1], nb[2], mb, cb[0], cb[1], cb[2], rb)
    js = json.dumps(meta).encode()
    with open(path, "wb") as f:
        f.write(b"SWM2" + struct.pack("<I", len(js)) + js + zlib.compress(bytes(buf), 9))
    print("WROTE", path, meta)


objs = [o for o in bpy.data.objects if not skip_object(o)]

if KIND == "printer":
    plate = find_printer_plate(objs)
    if plate is None:
        raise SystemExit("no build plate found in " + bpy.data.filepath)
    plo, phi = bbox(plate)
    c = Vector(((plo.x + phi.x) / 2, (plo.y + phi.y) / 2, phi.z))
    # everything lying on the plate (labels, marks, tabs) goes with it
    def on_plate(o):
        lo, hi = bbox(o)
        return (o is plate) or (lo.z >= plo.z - 0.0003 and hi.z <= phi.z + 0.0015 and lo.x >= plo.x - 0.003 and hi.x <= phi.x + 0.003 and lo.y >= plo.y - 0.02 and hi.y <= phi.y + 0.02)
    # a bed of the printer's own level with the plate's top (a glass bed under a coated
    # surface) would hide the plate put in its place
    def level_bed(o):
        lo, hi = bbox(o)
        return (o.type == 'MESH' and abs(hi.z - phi.z) < 0.0005 and hi.z - lo.z < 0.006
                and hi.x - lo.x > 0.6 * (phi.x - plo.x) and lo.x >= plo.x - 0.01 and hi.x <= phi.x + 0.01)
    on_plate_only = on_plate
    on_plate = lambda o: on_plate_only(o) or level_bed(o)
    # the printer's own nozzle: left out, the app draws the nozzle that is installed there
    # (and swaps it); its tip is kept in the metadata
    nozzles = [o for o in objs if o.type == 'MESH' and re.search(r"nozzle", o.name.lower()) and not re.search(r"wip|strip|brush|clean|cover|sock", o.name.lower())]
    nozzle = min(nozzles, key=lambda o: bbox(o)[0].z) if nozzles else None
    removed = [o.name for o in objs if on_plate(o)]
    keep = [o for o in objs if not on_plate(o) and o is not nozzle]
    xf = lambda p: ((p - c) * 1000.0)
    tris = []
    for o in keep:
        tris += tris_of(o, xf)
    lo = [min(p[i] for t in tris for p in t[0]) for i in range(3)]
    hi = [max(p[i] for t in tris for p in t[0]) for i in range(3)]
    meta = {
        "kind": "printer",
        "plate": [(phi.x - plo.x) * 1000.0, (phi.y - plo.y) * 1000.0],
        "removed": removed,
        "bbox": [lo, hi],
    }
    if nozzle is not None:
        nlo, nhi = bbox(nozzle)
        tip = Vector(((nlo.x + nhi.x) / 2, (nlo.y + nhi.y) / 2, nlo.z))
        meta["nozzle"] = list((tip - c) * 1000.0)
        meta["nozzle_width"] = max(nhi.x - nlo.x, nhi.y - nlo.y) * 1000.0
    write(OUT, meta, tris)
elif KIND == "nozzle":
    # kept as modelled: the tip at the origin, the thread up along +Z (mm)
    xf = lambda p: (p * 1000.0)
    tris = []
    for o in objs:
        tris += tris_of(o, xf)
    lo = [min(p[i] for t in tris for p in t[0]) for i in range(3)]
    hi = [max(p[i] for t in tris for p in t[0]) for i in range(3)]
    write(OUT, {"kind": "nozzle", "bbox": [lo, hi]}, tris)
elif KIND == "spool":
    # one spool for every filament (they share their geometry): the spool body, and the
    # filament wound on it apart, coloured by the app. Centre of the spool at the origin,
    # its axis along +Y (Z up, mm). The label (a picture) is left out.
    xf = lambda p: ((p - Vector((0.0, 0.0, 0.1))) * 1000.0)
    shell, fil = [], []
    for o in objs:
        n = o.name.lower()
        if n.endswith("__label"):
            continue
        (fil if (n.endswith("__winding") or n.endswith("__fill")) else shell).extend(tris_of(o, xf))
    write(OUT, {"kind": "spool_shell"}, shell)
    write(argv[3], {"kind": "spool_filament"}, fil)
else:
    meshes = [o for o in objs if o.type == 'MESH']
    plate = max(meshes, key=lambda o: (bbox(o)[1].x - bbox(o)[0].x) * (bbox(o)[1].y - bbox(o)[0].y))
    plo, phi = bbox(plate)
    c = Vector(((plo.x + phi.x) / 2, (plo.y + phi.y) / 2, phi.z))
    xf = lambda p: ((p - c) * 1000.0)
    tris = []
    for o in objs:
        tris += tris_of(o, xf)
    # glass plates stay see-through only at the edge; the top is drawn with the texture
    meta = {
        "kind": "plate",
        "size": [(phi.x - plo.x) * 1000.0, (phi.y - plo.y) * 1000.0],
        "thickness": (phi.z - plo.z) * 1000.0,
        "texture": os.path.basename(OUT).replace(".swm", "_top.png"),
    }
    # the finish of the top surface (the texture holds its colour and pattern)
    top = [mat_info(sl.material) for sl in plate.material_slots if sl.material and "surface" in sl.material.name.lower()]
    top = [t for t in top if t] or [t for t in (mat_info(sl.material) for sl in plate.material_slots if sl.material) if t]
    if top:
        meta["top_metal"] = top[-1][2]
        meta["top_rough"] = top[-1][3]
        meta["top_glass"] = top[-1][1]
    write(OUT, meta, tris)
    # ---- top-down surface texture ----
    sc = bpy.context.scene
    for o in list(bpy.data.objects):
        if o.type in ('LIGHT', 'CAMERA') or (o.type in ('MESH', 'CURVE', 'FONT') and skip_object(o) and not o.hide_render):
            o.hide_render = True
    cam_data = bpy.data.cameras.new("swtop")
    cam_data.type = 'ORTHO'
    w, h = phi.x - plo.x, phi.y - plo.y
    cam_data.ortho_scale = max(w, h)
    cam = bpy.data.objects.new("swtop", cam_data)
    sc.collection.objects.link(cam)
    cam.location = (c.x, c.y, c.z + 0.5)
    cam.rotation_euler = (0, 0, 0)
    cam_data.clip_start = 0.01
    cam_data.clip_end = 2.0
    sc.camera = cam
    res = 768
    sc.render.resolution_x = res if w >= h else max(1, int(round(res * w / h)))
    sc.render.resolution_y = res if h >= w else max(1, int(round(res * h / w)))
    sc.render.resolution_percentage = 100
    sc.render.film_transparent = True
    sc.render.image_settings.file_format = 'PNG'
    sc.render.image_settings.color_mode = 'RGBA'
    try:
        sc.view_settings.view_transform = 'Standard'
    except Exception:
        pass
    world = bpy.data.worlds.new("swworld")
    world.use_nodes = True
    bg = world.node_tree.nodes.get("Background")
    # see-through plates show what is under them: the dark heater, not a white studio
    clear = any((mat_info(s.material) or (0, False))[1] for o in objs if o.type == 'MESH' for s in o.material_slots)
    bg.inputs[0].default_value = (0.05, 0.06, 0.06, 1.0) if clear else (1.0, 1.0, 1.0, 1.0)
    bg.inputs[1].default_value = 0.9
    sc.world = world
    sun = bpy.data.lights.new("swsun", 'SUN')
    sun.energy = 2.0
    so = bpy.data.objects.new("swsun", sun)
    so.rotation_euler = (0.35, -0.25, 0.0)
    sc.collection.objects.link(so)
    sc.render.engine = 'CYCLES'
    sc.cycles.samples = 24
    sc.cycles.device = 'CPU'
    try:
        sc.cycles.use_denoising = True
    except Exception:
        pass
    sc.render.filepath = os.path.join(os.path.dirname(OUT), meta["texture"])
    bpy.ops.render.render(write_still=True)
    print("TEXTURE", sc.render.filepath)
