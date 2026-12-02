//! The 3D models of real printers and build plates for the 3D-Druck view, converted from the
//! Blender files in `assets/3d-Printers` and `assets/Build-Plates` by
//! `tools/export_print_assets.sh` (".swm" meshes, "_top.png" plate textures).
//!
//! Printer meshes have the top centre of their own build plate at the origin (millimetres,
//! Z up, the plate itself left out); plate meshes have the centre of their top face there.

use crate::slicer::config::Plate;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Floats per vertex of a model: pos(3) normal(3) colour(3, sRGB) metallic roughness emissive.
pub const STRIDE: usize = 12;

/// A converted model: triangles with their finish (`STRIDE` floats per vertex), opaque and
/// see-through.
pub struct ModelMesh {
    pub opaque: Vec<f32>,
    pub glass: Vec<f32>,
    pub meta: serde_json::Value,
}

impl ModelMesh {
    fn pair(&self, key: &str) -> Option<[f64; 2]> {
        let a = self.meta.get(key)?.as_array()?;
        Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
    }
    /// Printer: size of its own build plate (mm). Plate: its outline size (mm).
    pub fn plate_size(&self) -> Option<[f64; 2]> {
        self.pair("plate").or_else(|| self.pair("size"))
    }
    /// Plate: finish of its top surface (metallic, roughness, see-through).
    pub fn top_finish(&self) -> [f32; 3] {
        let f = |k: &str, d: f64| self.meta.get(k).and_then(|v| v.as_f64()).unwrap_or(d) as f32;
        let glass = self.meta.get("top_glass").and_then(|v| v.as_bool()).unwrap_or(false);
        [f("top_metal", 0.0), f("top_rough", 0.6), glass as u8 as f32]
    }
    /// Printer: tip of its nozzle (mm, relative to the plate's top centre, Z up).
    pub fn nozzle_tip(&self) -> Option<[f64; 3]> {
        let a = self.meta.get("nozzle")?.as_array()?;
        Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
    }
    /// Printer: bounding box (mm, relative to the plate's top centre).
    pub fn bbox(&self) -> Option<([f64; 3], [f64; 3])> {
        let b = self.meta.get("bbox")?.as_array()?;
        let v = |x: &serde_json::Value| -> Option<[f64; 3]> {
            let a = x.as_array()?;
            Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
        };
        Some((v(b.first()?)?, v(b.get(1)?)?))
    }
}

/// One build plate from `assets/Build-Plates/Models`.
pub struct PlateAsset {
    /// file stem, e.g. "01_Bambu_Textured_Gold" (stored in the printer settings)
    pub id: String,
    /// shown name, e.g. "Bambu Textured Gold"
    pub name: String,
    /// the surface kind the slicer uses for it
    pub kind: Plate,
    pub mesh: PathBuf,
    pub texture: PathBuf,
}

/// Where the assets folder is: next to the program, in the macOS bundle, or the source tree.
pub fn assets_root() -> Option<PathBuf> {
    static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    ROOT.get_or_init(|| {
        let mut c: Vec<PathBuf> = vec![];
        if let Ok(exe) = std::env::current_exe() {
            if let Some(d) = exe.parent() {
                c.push(d.join("assets"));
                c.push(d.join("../Resources/assets"));
                c.push(d.join("../share/solidwork/assets"));
                c.push(d.join("../../assets"));
            }
        }
        if let Ok(d) = std::env::current_dir() {
            c.push(d.join("assets"));
        }
        c.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets"));
        c.into_iter().find(|p| p.join("3d-Printers").is_dir() || p.join("Build-Plates").is_dir())
    })
    .clone()
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase()
}

fn files(dir: &Path, ext: &str, deep: bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    v.sort();
    for p in v {
        if p.is_dir() {
            if deep {
                files(&p, ext, deep, out);
            }
        } else if p.extension().and_then(|e| e.to_str()) == Some(ext) {
            out.push(p);
        }
    }
}

/// The surface kind of a plate from its name.
pub fn plate_kind(name: &str) -> Plate {
    let n = name.to_lowercase();
    if n.contains("glass") {
        Plate::Glass
    } else if n.contains("engineering") {
        Plate::EngineeringPlate
    } else if n.contains("cool") || n.contains("cold") || n.contains("supertack") || n.contains("purple") {
        Plate::CoolPlate
    } else if n.contains("smooth") || n.contains("satin") {
        Plate::SmoothPei
    } else {
        Plate::TexturedPei
    }
}

/// Every build plate model there is (sorted by its number).
pub fn plates() -> &'static [PlateAsset] {
    static LIST: OnceLock<Vec<PlateAsset>> = OnceLock::new();
    LIST.get_or_init(|| {
        let Some(root) = assets_root() else { return vec![] };
        let mut v = vec![];
        files(&root.join("Build-Plates/Models"), "swm", false, &mut v);
        v.into_iter()
            .filter_map(|p| {
                let id = p.file_stem()?.to_str()?.to_string();
                // "01_Bambu_Textured_Gold" → "Bambu Textured Gold"
                let words: Vec<&str> = id.split('_').collect();
                let skip = usize::from(words.first().is_some_and(|w| w.chars().all(|c| c.is_ascii_digit())));
                let name = words[skip..].join(" ");
                let texture = p.with_file_name(format!("{}_top.png", id));
                Some(PlateAsset { kind: plate_kind(&name), name, mesh: p, texture, id })
            })
            .collect()
    })
}

pub fn plate(id: &str) -> Option<&'static PlateAsset> {
    if id.is_empty() {
        return None;
    }
    plates().iter().find(|p| p.id == id)
}

/// The model of a printer ("Bambu Lab" + "P1S" → `Bambu_Lab_P1S.swm`), if there is one.
pub fn printer_model(vendor: &str, model: &str) -> Option<PathBuf> {
    static LIST: OnceLock<Vec<(String, PathBuf)>> = OnceLock::new();
    let list = LIST.get_or_init(|| {
        let Some(root) = assets_root() else { return vec![] };
        let mut v = vec![];
        files(&root.join("3d-Printers/Models"), "swm", true, &mut v);
        v.into_iter().filter_map(|p| Some((norm(p.file_stem()?.to_str()?), p))).collect()
    });
    let key = norm(&format!("{}{}", vendor, model));
    let bare = norm(model);
    list.iter().find(|(k, _)| *k == key).or_else(|| list.iter().find(|(k, _)| !bare.is_empty() && *k == bare)).map(|(_, p)| p.clone())
}

/// How many printer models there are.
pub fn printer_count() -> usize {
    let Some(root) = assets_root() else { return 0 };
    let mut v = vec![];
    files(&root.join("3d-Printers/Models"), "swm", true, &mut v);
    v.len()
}

/// Loads a ".swm" (cached: each file is read once).
pub fn load(path: &Path) -> Result<Arc<ModelMesh>, String> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<ModelMesh>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(m) = cache.lock().ok().and_then(|c| c.get(path).cloned()) {
        return Ok(m);
    }
    let data = std::fs::read(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let m = Arc::new(parse(&data).map_err(|e| format!("{}: {}", path.display(), e))?);
    if let Ok(mut c) = cache.lock() {
        c.insert(path.to_path_buf(), m.clone());
    }
    Ok(m)
}

pub fn parse(data: &[u8]) -> Result<ModelMesh, String> {
    if data.len() < 8 || !matches!(&data[..4], b"SWM1" | b"SWM2" | b"SWM3") {
        return Err("kein SWM1-Modell".into());
    }
    let jl = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let js = data.get(8..8 + jl).ok_or("Datei zu kurz")?;
    let meta: serde_json::Value = serde_json::from_slice(js).map_err(|e| e.to_string())?;
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib(&data[8 + jl..]).map_err(|e| format!("{:?}", e))?;
    let n_opaque = meta.get("opaque").and_then(|v| v.as_u64()).unwrap_or(0) as usize * 3;
    // SWM3 had a baked shadow in byte 20 and 24-byte vertices; it is not used
    let size = if &data[..4] == b"SWM3" { 24 } else { 20 };
    let nv = raw.len() / size;
    let mut opaque = Vec::with_capacity(n_opaque.min(nv) * STRIDE);
    let mut glass = Vec::with_capacity(nv.saturating_sub(n_opaque) * STRIDE);
    for (i, v) in raw.chunks_exact(size).enumerate() {
        let f = |k: usize| f32::from_le_bytes([v[k], v[k + 1], v[k + 2], v[k + 3]]);
        let n = |k: usize| (v[k] as i8) as f32 / 127.0;
        let c = |k: usize| v[k] as f32 / 255.0;
        let out = if i < n_opaque { &mut opaque } else { &mut glass };
        // byte 15: metallic 0..127, +128 emissive; byte 19: roughness (SWM1: 0 and 255)
        let m = v[15];
        out.extend_from_slice(&[f(0), f(4), f(8), n(12), n(13), n(14), c(16), c(17), c(18), (m & 127) as f32 / 127.0, c(19), (m >> 7) as f32]);
    }
    Ok(ModelMesh { opaque, glass, meta })
}

/// A plate's top-down texture (RGBA, cached).
pub fn texture(path: &Path) -> Option<Arc<image::RgbaImage>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<image::RgbaImage>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(t) = cache.lock().ok().and_then(|c| c.get(path).cloned()) {
        return Some(t);
    }
    let img = Arc::new(image::open(path).ok()?.to_rgba8());
    if let Ok(mut c) = cache.lock() {
        c.insert(path.to_path_buf(), img.clone());
    }
    Some(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(plate_kind("Bambu Engineering Black"), Plate::EngineeringPlate);
        assert_eq!(plate_kind("Glass Build Plate"), Plate::Glass);
        assert_eq!(plate_kind("Artillery M1 PEI Cold"), Plate::CoolPlate);
        assert_eq!(plate_kind("Prusa Smooth PEI"), Plate::SmoothPei);
        assert_eq!(plate_kind("Bambu Textured Gold"), Plate::TexturedPei);
    }

    #[test]
    fn printer_and_plate_assets_load() {
        let Some(p) = printer_model("Bambu Lab", "P1S") else { return };
        let m = load(&p).unwrap();
        assert!(m.opaque.len() > STRIDE * 1000);
        assert_eq!(m.opaque.len() % (3 * STRIDE), 0);
        // real finishes: some metal, some rough plastic
        assert!(m.opaque.chunks_exact(STRIDE).any(|v| v[9] > 0.5));
        assert!(m.opaque.chunks_exact(STRIDE).any(|v| v[9] < 0.1 && v[10] > 0.4));
        assert!(m.plate_size().is_some() && m.bbox().is_some());
        for pl in plates() {
            let m = load(&pl.mesh).unwrap();
            assert!(!m.opaque.is_empty(), "{}", pl.id);
            assert!(pl.texture.is_file(), "{}", pl.id);
        }
    }
}
