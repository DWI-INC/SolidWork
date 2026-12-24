//! 3D-Druck: the slicer inside SolidWork. A ribbon tab with printer, filament and quality, the part
//! on the printer's build plate (lay flat, turn, copies), slicing in the background, a preview
//! of the printed part in the filament's colour (or by feature, speed, flow, fan, …) with a
//! layer and a move slider, statistics, and the G-code export.

use super::icons::{self, Icon};
use super::print_gl::{Beads, Colors, Frame as GlFrame, PlateRenderer, Scene};
use super::print_models;
use super::ribbon::{drop_menu, group, large, menu_row, small, split, stack, theme::*, tiny};
use super::*;
use crate::slicer::calibrate::{CalibKind, Calibration};
use crate::slicer::config::*;
use crate::slicer::gcode::{self, Kind};
use crate::slicer::mesh::{self as smesh, Mesh, Placement};
use crate::slicer::plan::Role;
use crate::slicer::network::{self, Connection, HostKind};
use crate::slicer::{self, printers, zoffset, Progress, Settings, Sliced};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind};
use glam::{DMat3, DVec3};
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

#[path = "print_advanced.rs"]
mod print_advanced;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorMode {
    Realistic,
    Feature,
    Speed,
    Height,
    Width,
    Flow,
    Fan,
    Temp,
    LayerTime,
    /// nozzle height of the move's end (non-planar paths)
    NozzleZ,
    /// extruder (multi-material)
    Tool,
}

impl ColorMode {
    pub const ALL: [ColorMode; 11] = [
        ColorMode::Realistic,
        ColorMode::Feature,
        ColorMode::Speed,
        ColorMode::Height,
        ColorMode::Width,
        ColorMode::Flow,
        ColorMode::Fan,
        ColorMode::Temp,
        ColorMode::LayerTime,
        ColorMode::NozzleZ,
        ColorMode::Tool,
    ];
    pub fn name(&self) -> &'static str {
        match self {
            ColorMode::Realistic => "Realistisch",
            ColorMode::Feature => "Linientyp",
            ColorMode::Speed => "Geschwindigkeit",
            ColorMode::Height => "Schichthöhe",
            ColorMode::Width => "Linienbreite",
            ColorMode::Flow => "Volumenstrom",
            ColorMode::Fan => "Lüfter",
            ColorMode::Temp => "Temperatur",
            ColorMode::LayerTime => "Schichtzeit",
            ColorMode::NozzleZ => "Düsenhöhe",
            ColorMode::Tool => "Werkzeug",
        }
    }
    fn unit(&self) -> &'static str {
        match self {
            ColorMode::Speed => "mm/s",
            ColorMode::Height | ColorMode::Width => "mm",
            ColorMode::Flow => "mm³/s",
            ColorMode::Fan => "%",
            ColorMode::Temp => "°C",
            ColorMode::LayerTime => "s",
            ColorMode::NozzleZ => "mm",
            _ => "",
        }
    }
}

/// A finished slice with the preview geometry built beside it.
pub struct Ready {
    pub sliced: Sliced,
    pub beads: Arc<Beads>,
    pub settings: Settings,
}

type JobOut = Arc<Mutex<Option<Result<Ready, String>>>>;

/// What a network job was for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NetWhat {
    Test,
    Send,
    Gcode,
}

/// A network request to the printer running in the background.
pub struct NetJob {
    what: NetWhat,
    out: Arc<Mutex<Option<Result<String, String>>>>,
}

pub struct Job {
    pub prog: Arc<Progress>,
    out: JobOut,
    key: u64,
}

/// The part as modelled, in the printer frame (Z up), with smooth normals for display.
/// Another part on the print plate, next to the open one.
pub struct PlateItem {
    pub name: String,
    pub mesh: Arc<Mesh>,
    shade: Arc<Vec<[(DVec3, DVec3); 3]>>,
    pub placement: Placement,
}

impl PlateItem {
    pub fn new(name: String, mesh: Mesh) -> PlateItem {
        let shade = (0..mesh.t.len())
            .map(|i| {
                let [a, b, c] = mesh.tri(i);
                let n = (b - a).cross(c - a).normalize_or_zero();
                [(a, n), (b, n), (c, n)]
            })
            .collect();
        PlateItem { name, mesh: Arc::new(mesh), shade: Arc::new(shade), placement: Placement::default() }
    }
}

struct Part {
    gen: u64,
    mesh: Arc<Mesh>,
    /// triangles: 3 × (position, normal)
    shade: Arc<Vec<[(DVec3, DVec3); 3]>>,
}

#[derive(Clone)]
pub struct PrinterDlg {
    pub draft: Printer,
    pub filter: String,
    pub sel: Option<usize>,
}

pub struct PrintUi {
    /// the 3D-Druck application is open (its tab is shown)
    pub open: bool,
    pub settings: Settings,
    pub quality: usize,
    pub placement: Placement,
    /// Neu ▸ Slicer: name of the print project and the part it is for
    pub project: Option<(String, String)>,
    /// further parts printed together with the open one
    pub plate: Vec<PlateItem>,
    /// a calibration print replaces everything on the plate while it is chosen
    pub calib_item: Option<PlateItem>,
    pub calib_pick: usize,
    pub user_printers: Vec<Printer>,
    pub job: Option<Job>,
    pub ready: Option<Arc<Ready>>,
    pub ready_key: u64,
    pub error: Option<String>,
    pub preview: bool,
    pub mode: ColorMode,
    pub layer_lo: usize,
    pub layer_hi: usize,
    /// moves shown of the top layer (usize::MAX = all)
    pub cut: usize,
    pub show_travel: bool,
    pub show_ghost: bool,
    /// show the part inside the 3D model of the printer ("3D-Drucker"), not just on the plate
    pub in_printer: bool,
    pub hidden: HashSet<Role>,
    pub camera: Camera,
    pub(super) cam_init: bool,
    pub panel_tab: usize,
    pub printer_dlg: Option<PrinterDlg>,
    pub stats_open: bool,
    pub lay_flat_pick: bool,
    /// painting on the part: which mark, brush radius (mm), placement the marks belong to
    pub paint_tool: Option<PaintKind>,
    pub paint_radius: f64,
    paint_place: String,
    drag: Option<[f64; 2]>,
    part: Option<Part>,
    pub(super) scene: Option<(u64, Arc<Scene>, usize)>,
    pub(super) colors: Option<(u64, Arc<Colors>)>,
    /// colour-scale range of the legend: (result, mode, range)
    range_cache: Option<(usize, ColorMode, (f32, f32))>,
    gpu: Arc<Mutex<Option<PlateRenderer>>>,
    counter: u64,
    hover_part: bool,
    /// a slider is being dragged: 0 none, 1 low, 2 high, 3 move
    slider_drag: u8,
    /// the printer on the network (upload, start, live commands)
    pub net: Connection,
    pub net_open: bool,
    pub net_job: Option<NetJob>,
    /// last answer of the printer, shown in the network dialog
    pub net_status: Option<Result<String, String>>,
    pub zoff_open: bool,
    /// "Automatisch" was pressed: decide about support once the slice is back
    auto_support: bool,
    /// the layer event being set up in the panel (its `layer` is unused)
    pub ev_draft: LayerEvent,
    /// layers typed for it, 1-based ("12, 30-32")
    pub ev_layers: String,
    pub ev_error: Option<String>,
    /// re-slice after a layer event change: keep the slider where it is
    keep_view: bool,
    /// search text of the settings panel
    pub search: String,
    /// Printables shown over the viewport
    pub web_open: bool,
    pub web: Option<super::webview::Web>,
    /// where the web view goes this frame (egui points)
    web_rect: Option<Rect>,
    /// downloaded model files (newest last), offered for import
    pub web_files: Vec<std::path::PathBuf>,
    pub web_status: String,
    /// the nozzle picker and the swap animation
    pub nozzle_dlg: Option<super::nozzle_swap::NozzleDlg>,
    pub nozzle_anim: Option<super::nozzle_swap::NozzleAnim>,
    pub(super) nozzle_gpu: Arc<Mutex<Option<super::nozzle_swap::NozzleRenderer>>>,
    /// the spool swap when the filament changes
    pub fil_anim: Option<super::filament_swap::FilAnim>,
    pub(super) fil_gpu: Arc<Mutex<Option<super::filament_swap::FilRenderer>>>,
}

impl Default for PrintUi {
    fn default() -> Self {
        let settings = Settings::default();
        PrintUi {
            open: false,
            settings,
            quality: 3,
            placement: Placement::default(),
            project: None,
            plate: vec![],
            calib_item: None,
            calib_pick: 0,
            user_printers: vec![],
            job: None,
            ready: None,
            ready_key: 0,
            error: None,
            preview: false,
            mode: ColorMode::Realistic,
            layer_lo: 0,
            layer_hi: usize::MAX,
            cut: usize::MAX,
            show_travel: false,
            show_ghost: false,
            in_printer: false,
            hidden: HashSet::new(),
            camera: Camera::default(),
            cam_init: false,
            panel_tab: 0,
            printer_dlg: None,
            stats_open: false,
            lay_flat_pick: false,
            paint_tool: None,
            paint_radius: 3.0,
            paint_place: String::new(),
            drag: None,
            part: None,
            scene: None,
            colors: None,
            range_cache: None,
            gpu: Arc::new(Mutex::new(None)),
            counter: 1,
            hover_part: false,
            slider_drag: 0,
            net: Connection::default(),
            net_open: false,
            net_job: None,
            net_status: None,
            zoff_open: false,
            auto_support: false,
            ev_draft: LayerEvent { color: [40, 90, 220], ..Default::default() },
            ev_layers: String::new(),
            ev_error: None,
            keep_view: false,
            search: String::new(),
            web_open: false,
            web: None,
            web_rect: None,
            web_files: vec![],
            web_status: String::new(),
            nozzle_dlg: None,
            nozzle_anim: None,
            nozzle_gpu: Arc::new(Mutex::new(None)),
            fil_anim: None,
            fil_gpu: Arc::new(Mutex::new(None)),
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    settings: Settings,
    quality: usize,
    user_printers: Vec<Printer>,
    #[serde(default)]
    net: Connection,
    /// the part is shown in the 3D model of the printer
    #[serde(default)]
    in_printer: bool,
}

impl PrintUi {
    /// Settings kept between sessions.
    pub fn to_json(&self) -> String {
        let mut settings = self.settings.clone();
        settings.events.clear();
        settings.calibration = None;
        settings.process.paint.clear();
        serde_json::to_string(&Saved { settings, quality: self.quality, user_printers: self.user_printers.clone(), net: self.net.clone(), in_printer: self.in_printer }).unwrap_or_default()
    }
    pub fn load_json(&mut self, s: &str) {
        if let Ok(v) = serde_json::from_str::<Saved>(s) {
            if v.settings.validate().is_empty() {
                self.settings = v.settings;
            }
            self.quality = v.quality.min(5);
            self.user_printers = v.user_printers;
            self.net = v.net;
            self.in_printer = v.in_printer;
        }
    }
    fn next_gen(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
}

fn hash_of(parts: &[&str]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in parts {
        p.hash(&mut h);
    }
    h.finish()
}

fn rgbf(c: [u8; 3]) -> [f32; 3] {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]
}

/// Printer frame → SolidWork world (Y up).
fn w(p: DVec3) -> [f32; 3] {
    let q = smesh::printer_to_world(p);
    [q.x as f32, q.y as f32, q.z as f32]
}

fn wf(p: [f32; 3]) -> [f32; 3] {
    [p[0], p[2], -p[1]]
}

/// Appends a model from `print_models` (mm around the plate's top centre, Z up) at `at` on the
/// bed, scaled by `k` in X and Y, in world coordinates with its finish. `no_top` leaves out
/// the triangles on and above the plate's top (the textured quad shows them).
fn push_model(out: &mut Vec<f32>, src: &[f32], at: [f64; 2], k: f64, no_top: bool) {
    const S: usize = print_models::STRIDE;
    out.reserve(src.len());
    let (ox, oy, k) = (at[0] as f32, at[1] as f32, k as f32);
    for t in src.as_chunks::<{ 3 * S }>().0 {
        if no_top && (0..3).all(|i| t[i * S + 2] > -0.03) {
            continue;
        }
        for v in t.as_chunks::<S>().0 {
            let (x, y, z) = (v[0] * k + ox, v[1] * k + oy, v[2]);
            let (mut nx, mut ny, nz) = (v[3], v[4], v[5]);
            if k != 1.0 {
                nx /= k;
                ny /= k;
            }
            let l = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);
            // printer frame → world (Y up): (x, z, -y)
            out.extend_from_slice(&[x, z, -y, nx / l, nz / l, -ny / l, v[6], v[7], v[8], v[9], v[10], v[11]]);
        }
    }
}

/// Tubes along the extrusion moves (four corners per point, mitred at the joints) and lines
/// for the travel moves.
/// Path points the preview may turn into tubes (~180 bytes each on the CPU and as much on the
/// GPU): about 450 MB for a print of any size. Beyond it the paths are drawn simplified.
pub const BEAD_BUDGET: usize = 2_500_000;

pub fn build_beads(moves: &[gcode::Move]) -> Beads {
    // merge points that lie within `tol` of a straight line; coarser until the print fits
    // count first (cheap), build once
    let mut tol = 0.005f32;
    let mut pts = count_points(moves, tol);
    while pts > BEAD_BUDGET && tol < 1.0 {
        tol *= 3.0;
        pts = count_points(moves, tol);
    }
    build_beads_tol(moves, tol, pts)
}

/// Runs of extrusions drawn as one tube: same role, width and height, joined end to start.
fn runs(moves: &[gcode::Move], mut f: impl FnMut(usize, usize)) {
    let n = moves.len();
    let same = |a: &gcode::Move, c: &gcode::Move| {
        a.role == c.role && (a.width - c.width).abs() < 1e-4 && (a.height - c.height).abs() < 1e-4 && (a.b[0] - c.a[0]).abs() < 1e-4 && (a.b[1] - c.a[1]).abs() < 1e-4 && (a.b[2] - c.a[2]).abs() < 1e-3
    };
    let seg_len = |m: &gcode::Move| ((m.b[0] - m.a[0]).powi(2) + (m.b[1] - m.a[1]).powi(2)).sqrt();
    let mut i = 0;
    while i < n {
        if moves[i].kind == Kind::Extrude && seg_len(&moves[i]) > 1e-5 {
            let mut j = i + 1;
            while j < n && moves[j].kind == Kind::Extrude && seg_len(&moves[j]) > 1e-5 && same(&moves[j - 1], &moves[j]) {
                j += 1;
            }
            f(i, j);
            i = j;
        } else {
            i += 1;
        }
    }
}

fn count_points(moves: &[gcode::Move], tol: f32) -> usize {
    let mut total = 0;
    let mut all = vec![];
    runs(moves, |i, j| {
        all.clear();
        all.push(moves[i].a);
        all.extend(moves[i..j].iter().map(|m| m.b));
        total += keep_points(&all, tol).len();
    });
    total
}

fn build_beads_tol(moves: &[gcode::Move], tol: f32, pts: usize) -> Beads {
    let n = moves.len();
    let mut b = Beads { idx_before: vec![0; n + 1], travel_before: vec![0; n + 1], ..Default::default() };
    b.pos.reserve(pts * 12);
    b.nrm.reserve(pts * 16);
    b.idx.reserve(pts * 24 + 64);
    b.point_move.reserve(pts);
    let same = |a: &gcode::Move, c: &gcode::Move| {
        a.role == c.role && (a.width - c.width).abs() < 1e-4 && (a.height - c.height).abs() < 1e-4 && (a.b[0] - c.a[0]).abs() < 1e-4 && (a.b[1] - c.a[1]).abs() < 1e-4 && (a.b[2] - c.a[2]).abs() < 1e-3
    };
    let seg_len = |m: &gcode::Move| ((m.b[0] - m.a[0]).powi(2) + (m.b[1] - m.a[1]).powi(2)).sqrt();
    let mut i = 0;
    while i < n {
        let m = &moves[i];
        if m.kind == Kind::Extrude && seg_len(m) > 1e-5 {
            let mut j = i + 1;
            while j < n && moves[j].kind == Kind::Extrude && seg_len(&moves[j]) > 1e-5 && same(&moves[j - 1], &moves[j]) {
                j += 1;
            }
            emit_run(&mut b, moves, i, j, tol);
            i = j;
        } else {
            b.idx_before[i] = b.idx.len() as u32;
            b.travel_before[i] = (b.travel.len() / 3) as u32;
            if matches!(m.kind, Kind::Travel | Kind::Wipe) {
                b.travel.extend_from_slice(&wf(m.a));
                b.travel.extend_from_slice(&wf(m.b));
                b.travel_move.push(i as u32);
                b.travel_move.push(i as u32);
            }
            i += 1;
        }
    }
    b.idx_before[n] = b.idx.len() as u32;
    b.travel_before[n] = (b.travel.len() / 3) as u32;
    b.pos.shrink_to_fit();
    b.nrm.shrink_to_fit();
    b.idx.shrink_to_fit();
    b
}

/// Points of a polyline to keep: the ends, and every point the straight chord between the
/// kept neighbours would miss by more than `tol` (greedy, at most 64 points per chord).
fn keep_points(pts: &[[f32; 3]], tol: f32) -> Vec<usize> {
    let n = pts.len();
    if n <= 2 || tol <= 0.0 {
        return (0..n).collect();
    }
    let off = |p: [f32; 3], a: [f32; 3], c: [f32; 3]| {
        let (dx, dy) = (c[0] - a[0], c[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        let (px, py) = (p[0] - a[0], p[1] - a[1]);
        if l2 < 1e-12 {
            return (px * px + py * py).sqrt();
        }
        let t = ((px * dx + py * dy) / l2).clamp(0.0, 1.0);
        ((px - t * dx).powi(2) + (py - t * dy).powi(2)).sqrt()
    };
    let mut keep = vec![0];
    let mut a = 0;
    for k in 1..n - 1 {
        let c = k + 1;
        let fits = c - a <= 64 && (a + 1..c).all(|q| off(pts[q], pts[a], pts[c]) <= tol);
        if !fits {
            keep.push(k);
            a = k;
        }
    }
    keep.push(n - 1);
    keep
}

fn emit_run(b: &mut Beads, moves: &[gcode::Move], i: usize, j: usize, tol: f32) {
    // points of the run: start of the first move, then every end; only those that shape it
    let mut all: Vec<[f32; 3]> = vec![moves[i].a];
    all.extend(moves[i..j].iter().map(|m| m.b));
    let keep = keep_points(&all, tol);
    let pts: Vec<[f32; 3]> = keep.iter().map(|&k| all[k]).collect();
    let (wd, h) = (moves[i].width.max(0.05), moves[i].height.max(0.02));
    let np = pts.len();
    let dir = |k: usize| {
        let (a, c) = (pts[k], pts[k + 1]);
        let (dx, dy) = (c[0] - a[0], c[1] - a[1]);
        let l = (dx * dx + dy * dy).sqrt().max(1e-9);
        [dx / l, dy / l]
    };
    let base = (b.pos.len() / 3) as u32;
    for k in 0..np {
        let d = if k == 0 {
            dir(0)
        } else if k == np - 1 {
            dir(np - 2)
        } else {
            let (d0, d1) = (dir(k - 1), dir(k));
            let s = [d0[0] + d1[0], d0[1] + d1[1]];
            let l = (s[0] * s[0] + s[1] * s[1]).sqrt();
            if l < 1e-4 {
                d1
            } else {
                [s[0] / l, s[1] / l]
            }
        };
        // left of the direction; scaled to keep the width through the turn
        let mut side = [-d[1], d[0]];
        if k > 0 && k < np - 1 {
            let d0 = dir(k - 1);
            let s0 = [-d0[1], d0[0]];
            let c = (side[0] * s0[0] + side[1] * s0[1]).max(0.5);
            side = [side[0] / c, side[1] / c];
        }
        let p = pts[k];
        let hw = wd / 2.0;
        let corners = [
            ([p[0] - side[0] * hw, p[1] - side[1] * hw, p[2] - h / 2.0], [-side[0], -side[1], 0.0]),
            ([p[0], p[1], p[2]], [0.0, 0.0, 1.0]),
            ([p[0] + side[0] * hw, p[1] + side[1] * hw, p[2] - h / 2.0], [side[0], side[1], 0.0]),
            ([p[0], p[1], p[2] - h], [0.0, 0.0, -1.0]),
        ];
        for (q, nrm) in corners {
            b.pos.extend_from_slice(&wf(q));
            let nw = wf(nrm);
            let l = (nw[0] * nw[0] + nw[1] * nw[1] + nw[2] * nw[2]).sqrt().max(1e-6);
            b.nrm.extend_from_slice(&[(nw[0] / l * 127.0) as i8, (nw[1] / l * 127.0) as i8, (nw[2] / l * 127.0) as i8, 0]);
        }
        let orig = keep[k];
        b.point_move.push(if orig == 0 { i as u32 } else { (i + orig - 1) as u32 });
    }
    let v = |k: usize, c: u32| base + k as u32 * 4 + c;
    for s in 0..np - 1 {
        // every move this tube segment stands for starts where the segment starts
        let at = b.idx.len() as u32;
        let tr = (b.travel.len() / 3) as u32;
        for orig in keep[s]..keep[s + 1] {
            b.idx_before[i + orig] = at;
            b.travel_before[i + orig] = tr;
        }
        if s == 0 {
            b.idx.extend_from_slice(&[v(0, 0), v(0, 1), v(0, 2), v(0, 0), v(0, 2), v(0, 3)]);
        }
        for c in 0..4u32 {
            let c1 = (c + 1) % 4;
            b.idx.extend_from_slice(&[v(s, c), v(s + 1, c), v(s + 1, c1), v(s, c), v(s + 1, c1), v(s, c1)]);
        }
        if s == np - 2 {
            let e = np - 1;
            b.idx.extend_from_slice(&[v(e, 0), v(e, 1), v(e, 2), v(e, 0), v(e, 2), v(e, 3)]);
        }
    }
}

fn ramp_u8(t: f32) -> [u8; 3] {
    let c = super::livesim::ramp(t);
    [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8]
}

/// Value of a move in a scalar colour mode.
fn value(mode: ColorMode, m: &gcode::Move, r: &Ready) -> f32 {
    match mode {
        ColorMode::Speed => m.speed,
        ColorMode::Height => m.height,
        ColorMode::Width => m.width,
        ColorMode::Flow => m.flow(&r.settings.filament),
        ColorMode::Fan => m.fan * 100.0,
        ColorMode::Temp => m.temp,
        ColorMode::LayerTime => r.sliced.out.stats.layer_time.get(m.layer as usize).copied().unwrap_or(0.0) as f32,
        ColorMode::NozzleZ => m.b[2],
        ColorMode::Tool => m.tool as f32,
        _ => 0.0,
    }
}

fn value_range(mode: ColorMode, r: &Ready) -> (f32, f32) {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for m in r.sliced.out.moves.iter().filter(|m| m.kind == Kind::Extrude) {
        let v = value(mode, m, r);
        lo = lo.min(v);
        hi = hi.max(v);
    }
    if !lo.is_finite() {
        (0.0, 1.0)
    } else {
        (lo, hi)
    }
}

fn build_colors(r: &Ready, mode: ColorMode, hidden: &HashSet<Role>, fil: [u8; 3], gen: u64) -> Colors {
    let moves = &r.sliced.out.moves;
    let (lo, hi) = value_range(mode, r);
    let span = (hi - lo).max(1e-6);
    let mut bead = Vec::with_capacity(r.beads.point_move.len() * 16);
    // filament colour per layer after the filament changes
    let mut layer_fil = r.settings.layer_colors(r.sliced.plan.layers.len());
    let base = r.settings.filament.color;
    for c in layer_fil.iter_mut() {
        if *c == base {
            *c = fil;
        } else {
            break;
        }
    }
    for &mi in &r.beads.point_move {
        let m = &moves[mi as usize];
        let c = match mode {
            ColorMode::Realistic => layer_fil.get(m.layer as usize).copied().unwrap_or(fil),
            ColorMode::Feature => m.role.color(),
            _ => ramp_u8((value(mode, m, r) - lo) / span),
        };
        let a = if hidden.contains(&m.role) { 0 } else { 255 };
        for _ in 0..4 {
            bead.extend_from_slice(&[c[0], c[1], c[2], a]);
        }
    }
    let mut travel = Vec::with_capacity(r.beads.travel_move.len() * 4);
    for &mi in &r.beads.travel_move {
        let c = if moves[mi as usize].kind == Kind::Wipe { [250, 220, 60, 255] } else { [56, 72, 200, 200] };
        travel.extend_from_slice(&c);
    }
    Colors { gen, bead, travel }
}

/// Plate index for the shader.
fn plate_index(p: Plate) -> i32 {
    match p {
        Plate::TexturedPei => 0,
        Plate::SmoothPei => 1,
        Plate::CoolPlate => 2,
        Plate::EngineeringPlate => 3,
        Plate::Glass => 4,
        Plate::Buildtak => 5,
    }
}

fn push_line(v: &mut Vec<f32>, a: [f32; 3], b: [f32; 3], c: [f32; 4]) {
    v.extend_from_slice(&a);
    v.extend_from_slice(&c);
    v.extend_from_slice(&b);
    v.extend_from_slice(&c);
}

// ------------------------------------------------------------------ settings rows
//
// Every setting is one row of the same height: the name on the left, the control right-aligned
// in a common column. With a search text, rows (and their section headers) that do not match
// are left out, so the same code draws the normal tabs and the search results.

const ROW_H: f32 = 28.0;
const ROW_PAD: f32 = 8.0;
const CTRL_H: f32 = 24.0;
const SECTION_TEXT: Color32 = Color32::from_rgb(92, 98, 106);

#[derive(Default)]
struct Filter {
    /// lower-case search text; empty = show everything
    q: String,
    /// tab the rows belong to (shown in the result headers)
    group: &'static str,
    /// section whose header is drawn before its first matching row
    pending: Option<String>,
    /// the section name itself matches: show all its rows
    section_hit: bool,
    hits: usize,
}

thread_local! {
    static FILTER: std::cell::RefCell<Filter> = std::cell::RefCell::new(Filter::default());
}

fn searching() -> bool {
    FILTER.with(|f| !f.borrow().q.is_empty())
}

fn search_begin(q: &str) {
    FILTER.with(|f| *f.borrow_mut() = Filter { q: q.trim().to_lowercase(), ..Default::default() });
}

fn search_group(g: &'static str) {
    FILTER.with(|f| {
        let mut f = f.borrow_mut();
        f.group = g;
        f.pending = None;
        f.section_hit = false;
    });
}

fn search_hits() -> usize {
    FILTER.with(|f| f.borrow().hits)
}

fn search_end() {
    search_begin("");
}

/// Matches the search text (every word somewhere in the text).
fn matches(q: &str, text: &str) -> bool {
    let t = text.to_lowercase();
    q.split_whitespace().all(|w| t.contains(w))
}

fn draw_section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(10.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    let p = ui.painter();
    let g = p.layout_no_wrap(title.to_uppercase(), FontId::proportional(11.5), SECTION_TEXT);
    let tw = g.size().x;
    p.galley(pos2(r.left() + ROW_PAD, r.center().y - g.size().y / 2.0), g, SECTION_TEXT);
    p.line_segment([pos2(r.left() + ROW_PAD + tw + 8.0, r.center().y), pos2(r.right() - ROW_PAD, r.center().y)], Stroke::new(1.0_f32, Color32::from_rgb(222, 226, 230)));
    ui.add_space(2.0);
}

/// Section header; while searching it waits for the first matching row.
fn section(ui: &mut egui::Ui, title: &str) {
    let pending = FILTER.with(|f| {
        let mut f = f.borrow_mut();
        if f.q.is_empty() {
            return false;
        }
        f.section_hit = matches(&f.q, title) || matches(&f.q, f.group);
        f.pending = Some(format!("{} · {}", f.group, title));
        true
    });
    if !pending {
        draw_section(ui, title);
    }
}

/// Whether a row with this label is shown; draws a waiting section header first.
fn row_visible(ui: &mut egui::Ui, label: &str) -> bool {
    let head = FILTER.with(|f| {
        let mut f = f.borrow_mut();
        if f.q.is_empty() {
            return Some(None);
        }
        if !(f.section_hit || matches(&f.q, label)) {
            return None;
        }
        f.hits += 1;
        Some(f.pending.take())
    });
    match head {
        None => false,
        Some(h) => {
            if let Some(h) = h {
                draw_section(ui, &h);
            }
            true
        }
    }
}

/// One settings row: `label` left, the control (`cw` wide) right-aligned; true when changed.
fn row(ui: &mut egui::Ui, label: &str, cw: f32, add: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    if !row_visible(ui, label) {
        return false;
    }
    let bg = ui.painter().add(egui::Shape::Noop);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    if ui.rect_contains_pointer(r) {
        ui.painter().set(bg, egui::Shape::rect_filled(r, 3.0, Color32::from_rgb(241, 245, 249)));
    }
    let cr = Rect::from_min_max(pos2(r.right() - ROW_PAD - cw, r.center().y - CTRL_H / 2.0), pos2(r.right() - ROW_PAD, r.center().y + CTRL_H / 2.0));
    let lr = Rect::from_min_max(pos2(r.left() + ROW_PAD, r.top()), pos2(cr.left() - 8.0, r.bottom()));
    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(13.0), TEXT);
    let cut = g.size().x > lr.width();
    ui.painter().with_clip_rect(lr).galley(pos2(lr.left(), lr.center().y - g.size().y / 2.0), g, TEXT);
    if cut {
        ui.interact(lr, ui.id().with(("pr_row_label", label)), Sense::hover()).on_hover_text(label);
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cr).layout(egui::Layout::right_to_left(egui::Align::Center)));
    add(&mut child)
}

/// A labelled number in the settings panel; true when changed.
fn num(ui: &mut egui::Ui, label: &str, v: &mut f64, lo: f64, hi: f64, unit: &str, dec: usize) -> bool {
    row(ui, label, 124.0, |ui| {
        ui.add_sized(vec2(42.0, CTRL_H), egui::Label::new(egui::RichText::new(unit).size(12.5).color(Color32::from_rgb(128, 134, 140))));
        let speed = ((hi - lo) / 400.0).max(10f64.powi(-(dec as i32)));
        ui.add_sized(vec2(76.0, CTRL_H), egui::DragValue::new(v).range(lo..=hi).speed(speed).max_decimals(dec).min_decimals(if dec > 0 { 1.min(dec) } else { 0 })).changed()
    })
}

fn int(ui: &mut egui::Ui, label: &str, v: &mut u32, lo: u32, hi: u32, unit: &str) -> bool {
    let mut f = *v as f64;
    let c = num(ui, label, &mut f, lo as f64, hi as f64, unit, 0);
    if c {
        *v = f.round().clamp(lo as f64, hi as f64) as u32;
    }
    c
}

fn pct(ui: &mut egui::Ui, label: &str, v: &mut f64, lo: f64, hi: f64) -> bool {
    let mut f = *v * 100.0;
    let c = num(ui, label, &mut f, lo * 100.0, hi * 100.0, "%", 0);
    if c {
        *v = (f / 100.0).clamp(lo, hi);
    }
    c
}

/// An on/off switch, right-aligned like every other control.
fn flag(ui: &mut egui::Ui, label: &str, v: &mut bool) -> bool {
    row(ui, label, 124.0, |ui| {
        // right edge in line with the number fields (the unit column stays free)
        ui.add_space(42.0);
        let (r, resp) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
        let t = ui.ctx().animate_bool(resp.id, *v);
        let on = super::themes::accent();
        let off = Color32::from_rgb(196, 201, 206);
        let col = Color32::from_rgb(
            (off.r() as f32 + (on.r() as f32 - off.r() as f32) * t) as u8,
            (off.g() as f32 + (on.g() as f32 - off.g() as f32) * t) as u8,
            (off.b() as f32 + (on.b() as f32 - off.b() as f32) * t) as u8,
        );
        let p = ui.painter();
        p.rect_filled(r, 10.0, if ui.is_enabled() { col } else { col.gamma_multiply(0.5) });
        let cx = r.left() + 10.0 + t * (r.width() - 20.0);
        p.circle(pos2(cx, r.center().y), 8.0, Color32::WHITE, Stroke::new(0.5_f32, Color32::from_rgb(150, 156, 162)));
        if resp.clicked() {
            *v = !*v;
        }
        resp.clicked()
    })
}

fn pick<T: Copy + PartialEq>(ui: &mut egui::Ui, key: &str, label: &str, v: &mut T, all: &[T], name: fn(&T) -> &'static str) -> bool {
    row(ui, label, 180.0, |ui| {
        let names: Vec<&str> = all.iter().map(name).collect();
        let mut cur = all.iter().position(|x| x == v).unwrap_or(0);
        if super::dlgkit::combo_h(ui, key, 180.0, CTRL_H, &mut cur, &names, true, None) {
            *v = all[cur];
            true
        } else {
            false
        }
    })
}

/// The build plate model (assets/Build-Plates): shown in the 3D view, sets the plate kind.
fn plate_model_pick(ui: &mut egui::Ui, p: &mut Printer) -> bool {
    let list = print_models::plates();
    if list.is_empty() || !matches!(p.shape, BedShape::Rect) {
        return false;
    }
    row(ui, "Plattenmodell", 180.0, |ui| {
        let mut names: Vec<&str> = vec!["Einfache Oberfläche"];
        names.extend(list.iter().map(|a| a.name.as_str()));
        let mut cur = list.iter().position(|a| a.id == p.plate_model).map(|k| k + 1).unwrap_or(0);
        if super::dlgkit::combo_h(ui, "pr_plate_model", 180.0, CTRL_H, &mut cur, &names, true, None) {
            match cur.checked_sub(1).and_then(|k| list.get(k)) {
                Some(a) => {
                    p.plate_model = a.id.clone();
                    p.plate = a.kind;
                }
                None => p.plate_model.clear(),
            }
            true
        } else {
            false
        }
    })
}

/// A small grey note under the settings (hidden while searching).
fn note(ui: &mut egui::Ui, text: &str) {
    if searching() {
        return;
    }
    ui.horizontal(|ui| {
        ui.add_space(ROW_PAD);
        ui.add(egui::Label::new(egui::RichText::new(text).size(11.5).color(Color32::from_rgb(128, 134, 140))).wrap());
    });
}

impl App {
    fn print_part_gen(&self) -> u64 {
        self.displayed().generation
    }

    /// Keeps the part mesh in step with the model.
    fn print_sync_part(&mut self) {
        let gen = self.print_part_gen();
        if self.print.part.as_ref().is_some_and(|p| p.gen == gen) {
            return;
        }
        let r = self.displayed();
        let tris = super::export::triangles(r);
        let mesh = Mesh::from_world_triangles(&tris);
        let t = &r.topo;
        let mut shade = Vec::with_capacity(tris.len());
        for (pi, p) in t.polys.iter().enumerate() {
            if p.len() < 3 {
                continue;
            }
            for k in 1..p.len() - 1 {
                let at = |j: usize| {
                    let pos = smesh::world_to_printer(t.positions[p[j]]);
                    let n = t.vnormals.get(pi).and_then(|v| v.get(j)).copied().unwrap_or(V3::Y);
                    (pos, smesh::world_to_printer(n))
                };
                shade.push([at(0), at(k), at(k + 1)]);
            }
        }
        self.print.part = Some(Part { gen, mesh: Arc::new(mesh), shade: Arc::new(shade) });
        self.print.scene = None;
    }

    fn print_key(&self) -> u64 {
        let s = serde_json::to_string(&self.print.settings).unwrap_or_default();
        let p = serde_json::to_string(&self.print.placement).unwrap_or_default();
        hash_of(&[&s, &p, &self.print_part_gen().to_string(), &self.print_plate_key()])
    }

    /// Puts a calibration print on the plate (alone) and sets its bands.
    pub fn print_calibrate(&mut self, kind: CalibKind) {
        let c = Calibration::suggest(kind, &self.print.settings);
        self.print.calib_item = Some(PlateItem::new(kind.name().into(), c.mesh()));
        self.print.calib_pick = 0;
        self.say(
            format!("3D-Druck: {} – {} von {} bis {} in {} Bändern. Slicen, drucken, dann das beste Band wählen und übernehmen.", kind.name(), kind.what(), c.label(0), c.label(c.bands as usize - 1), c.bands),
            MsgKind::Info,
        );
        self.print.settings.calibration = Some(c);
        self.print.paint_tool = None;
        self.print.settings.process.paint.clear();
        self.print.scene = None;
        self.fit_pending = true;
    }

    /// Writes the chosen band into the filament profile and leaves calibration.
    pub fn print_calibrate_apply(&mut self) {
        let Some(c) = self.print.settings.calibration.clone() else { return };
        let b = self.print.calib_pick.min(c.bands as usize - 1);
        c.apply(b, &mut self.print.settings);
        self.say(format!("3D-Druck: {} {} ins Filamentprofil „{}“ übernommen.", c.kind.what(), c.label(b), self.print.settings.filament.name), MsgKind::Success);
        self.print_calibrate_end();
    }

    pub fn print_calibrate_end(&mut self) {
        self.print.settings.calibration = None;
        self.print.calib_item = None;
        self.print.scene = None;
        self.fit_pending = true;
    }

    /// Takes back the last stroke: the run of marks of the same kind at the end.
    fn print_paint_undo(&mut self) {
        let p = &mut self.print.settings.process.paint;
        if let Some(k) = p.last().map(|m| m.kind) {
            let keep = p.iter().rposition(|m| m.kind != k).map(|i| i + 1).unwrap_or(0);
            // one stroke: marks laid down close together
            let mut cut = p.len() - 1;
            while cut > keep && {
                let (a, b) = (p[cut - 1].at, p[cut].at);
                ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt() < p[cut].r * 2.5
            } {
                cut -= 1;
            }
            p.truncate(cut);
        }
    }

    /// The placement the painted marks belong to: moving or turning the part drops them.
    fn print_place_key(&self) -> String {
        serde_json::to_string(&self.print.placement).unwrap_or_default()
    }

    /// The other parts on the plate and where they are.
    fn print_plate_key(&self) -> String {
        let calib = self.print.calib_item.as_ref().map(|c| format!("calib:{}:", Arc::as_ptr(&c.mesh) as usize)).unwrap_or_default();
        calib + &self.print.plate.iter().map(|it| format!("{}:{}:{}", it.name, Arc::as_ptr(&it.mesh) as usize, serde_json::to_string(&it.placement).unwrap_or_default())).collect::<Vec<_>>().join("|")
    }

    /// Adds parts (SolidWork parts or STL) to the print plate and arranges everything.
    pub fn print_plate_add(&mut self) {
        let dir = self.work_dir();
        self.pick(super::creo::PickMode::Open, "Teil zum Druckbett hinzufügen", "Teile (.swprt, .pfprt, .stl)", &["swprt", "pfprt", "stl"], Some(dir), "", |app, p| app.print_plate_add_paths(vec![p]));
    }

    /// Adds these parts to the print plate and arranges everything.
    pub fn print_plate_add_paths(&mut self, paths: Vec<std::path::PathBuf>) {
        let mut added = 0;
        for path in paths {
            let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            match Self::print_load_mesh(&path) {
                Ok(m) => {
                    self.print.plate.push(PlateItem::new(name, m));
                    added += 1;
                }
                Err(e) => self.say(format!("3D-Druck: {} – {}", name, e), MsgKind::Error),
            }
        }
        if added > 0 {
            self.print.scene = None;
            self.print_arrange();
        }
    }

    pub fn print_load_mesh(path: &std::path::Path) -> Result<Mesh, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("stl")) {
            return Mesh::from_stl(&bytes);
        }
        let data: crate::model::features::ModelData = serde_json::from_slice(&bytes).map_err(|e| format!("kein SolidWork-Teil ({})", e))?;
        let r = crate::model::regen::run(&data);
        let m = Mesh::from_world_triangles(&super::export::triangles(&r));
        if m.is_empty() {
            return Err("das Teil hat keine Geometrie".into());
        }
        Ok(m)
    }

    /// Lays all parts on the plate out side by side (each with its copies as one block).
    pub fn print_arrange(&mut self) {
        self.print_sync_part();
        let p = &self.print.settings.printer;
        let bed = p.bed_size();
        let gap = self.print.placement.spacing.max(4.0);
        let block = |pl: &Placement, m: &Mesh| {
            let mut c = pl.clone();
            c.center = Some([0.0, 0.0]);
            let (lo, hi) = c.apply(m, (0.0, 0.0)).bbox();
            (hi.x - lo.x, hi.y - lo.y)
        };
        let mut sizes = vec![];
        if let Some(part) = &self.print.part {
            sizes.push(block(&self.print.placement, &part.mesh));
        }
        for it in &self.print.plate {
            sizes.push(block(&it.placement, &it.mesh));
        }
        // a round bed: use the square inside the circle
        let (bx, by) = if p.shape == BedShape::Round { (p.bed_x / 2f64.sqrt(), p.bed_x / 2f64.sqrt()) } else { (p.bed_x, p.bed_y) };
        let off = if p.shape == BedShape::Round { [bed.0 / 2.0 - bx / 2.0, bed.1 / 2.0 - by / 2.0] } else { [0.0, 0.0] };
        match crate::slicer::fit::arrange(&sizes, bx - 2.0, by - 2.0, gap) {
            Some(c) => {
                let mut it = c.into_iter().map(|q| Some([q[0] + 1.0 + off[0], q[1] + 1.0 + off[1]]));
                if self.print.part.is_some() {
                    self.print.placement.center = it.next().flatten();
                }
                for x in self.print.plate.iter_mut() {
                    x.placement.center = it.next().flatten();
                }
                let n = self.print.plate.len() + 1;
                self.say(format!("3D-Druck: {} Teile auf dem Druckbett angeordnet.", n), MsgKind::Info);
            }
            None => self.say("3D-Druck: nicht alle Teile passen nebeneinander auf das Druckbett – Teile entfernen oder auf zwei Drucke aufteilen.", MsgKind::Warning),
        }
        self.print.scene = None;
    }

    /// The result on screen still matches the part and the settings.
    pub fn print_fresh(&self) -> bool {
        self.print.ready.is_some() && self.print.ready_key == self.print_key()
    }

    /// The part as placed for the Tipps card: size and whether it fits the build volume.
    /// Placing the mesh costs a pass over it, so the answer is kept until part, placement or
    /// printer change.
    pub(super) fn print_part_facts(&self, ctx: &egui::Context) -> Option<super::tipps_rules::PartInfo> {
        let p = &self.print.settings.printer;
        let key = hash_of(&[&serde_json::to_string(&self.print.placement).unwrap_or_default(), &self.print_part_gen().to_string(), &format!("{:?}{}{}{}", p.shape, p.bed_x, p.bed_y, p.height), &self.print_plate_key()]);
        let id = egui::Id::new("print_part_facts");
        if let Some((k, v)) = ctx.data(|d| d.get_temp::<(u64, Option<super::tipps_rules::PartInfo>)>(id)) {
            if k == key {
                return v;
            }
        }
        let v = self.placed_mesh().filter(|m| !m.is_empty()).map(|m| {
            let (lo, hi) = m.bbox();
            let fits = hi.z <= p.height + 1e-6 && [[lo.x, lo.y], [hi.x, lo.y], [hi.x, hi.y], [lo.x, hi.y]].iter().all(|c| p.on_bed(c[0], c[1]));
            super::tipps_rules::PartInfo { size: [hi.x - lo.x, hi.y - lo.y, hi.z - lo.z], fits }
        });
        ctx.data_mut(|d| d.insert_temp(id, (key, v)));
        v
    }

    fn print_tips_card(&mut self, ui: &egui::Ui, rect: Rect) {
        let part = self.print_part_facts(ui.ctx());
        let ready = self.print.ready.clone();
        let st = super::tipps_rules::SliceState {
            part,
            running: self.print.job.is_some(),
            error: self.print.error.as_deref(),
            sliced: ready.as_ref().map(|r| &r.sliced),
            fresh: self.print_fresh(),
            preview: self.print.preview,
        };
        let tips = super::tipps_rules::slicer(&self.print.settings, &st);
        // above the move slider of the preview, and above the progress box while slicing
        let lift = if (self.print.preview && self.print_top_moves() > 0) || self.print.job.is_some() { 60.0 } else { 0.0 };
        if let Some(key) = super::tipps::card(ui, rect, "slicer", &tips, lift) {
            self.print_tip_action(key);
        }
    }

    /// A button on the Tipps card was clicked.
    pub fn print_tip_action(&mut self, key: &str) {
        let q = &mut self.print.settings.process;
        match key {
            "fit" => self.print_fit(),
            "nozzle" => self.print_nozzle_open(),
            "layer" => {
                let h = super::tipps_rules::layer_for(self.print.settings.printer.nozzle);
                q.layer_height = h;
                self.say(format!("3D-Druck: Schichthöhe {} mm.", fmt_num(h, 2).replace('.', ",")), MsgKind::Info);
            }
            "brim" => {
                q.brim = Brim::Outer;
                q.brim_width = q.brim_width.max(5.0);
                self.say("3D-Druck: Rand (Brim) außen eingeschaltet.", MsgKind::Info);
            }
            "walls" => q.wall_loops = q.wall_loops.max(2),
            "top" => q.top_layers = super::tipps_rules::top_layers_for(q.layer_height),
            "support" => self.print_auto_support(),
            "layflat" => self.print_lay_flat_auto(),
            _ => {}
        }
    }

    /// Turns (or, if nothing else helps, scales) the part so that it fits the printer.
    pub fn print_fit(&mut self) {
        use crate::slicer::fit::{self, Fit, Volume};
        self.print_sync_part();
        let Some(part) = self.print.part.as_ref() else { return };
        let p = &self.print.settings.printer;
        let k = self.print.placement.scale.max(1e-6);
        // the fitter works at the current scale
        let v: Vec<DVec3> = part.mesh.v.iter().map(|q| *q * k).collect();
        let vol = Volume { x: p.bed_x - 1.0, y: p.bed_y - 1.0, z: p.height - 0.5, round: p.shape == BedShape::Round };
        let cur = DMat3::from_cols_array(&self.print.placement.rot);
        match fit::find(&v, cur, self.print.placement.turn, vol, true) {
            Fit::Already => self.say("3D-Druck: das Teil passt bereits in den Bauraum.", MsgKind::Info),
            Fit::Rotate { rot, turn } => {
                self.print.placement.rot = rot.to_cols_array();
                self.print.placement.turn = turn;
                self.print.placement.center = None;
                let how = if rot == cur { format!("um {}° gedreht", fmt_num(turn, 0)) } else { "auf eine andere Seite gelegt".to_string() };
                self.say(format!("3D-Druck: das Teil wurde {} und passt jetzt.", how), MsgKind::Success);
            }
            Fit::Scale { rot, turn, scale } => {
                self.print.placement.rot = rot.to_cols_array();
                self.print.placement.turn = turn;
                self.print.placement.center = None;
                self.print.placement.scale = k * scale;
                self.say(format!("3D-Druck: passt in keiner Lage in voller Größe – auf {} % verkleinert.", fmt_num(k * scale * 100.0, 1).replace('.', ",")), MsgKind::Warning);
            }
            Fit::None => {}
        }
        self.fit_pending = true;
    }

    pub(super) fn placed_mesh(&self) -> Option<Mesh> {
        let bed = self.print.settings.printer.bed_size();
        if let Some(c) = &self.print.calib_item {
            return Some(c.placement.apply(&c.mesh, bed));
        }
        let part = self.print.part.as_ref()?;
        let mut m = self.print.placement.apply(&part.mesh, bed);
        for it in &self.print.plate {
            m.append(&it.placement.apply(&it.mesh, bed));
        }
        Some(m)
    }

    pub fn print_slice(&mut self) {
        if self.print.job.is_some() {
            return;
        }
        self.print_sync_part();
        let Some(mesh) = self.placed_mesh() else { return };
        if mesh.is_empty() {
            self.say("3D-Druck: das Modell hat noch keine Geometrie zum Drucken.", MsgKind::Warning);
            return;
        }
        if self.print.settings.nozzle_mismatch() {
            self.print.error = Some(format!("{}.", NOZZLE_MISMATCH));
            self.print_nozzle_check();
            return;
        }
        let errs = self.print.settings.validate();
        if !errs.is_empty() {
            self.print.error = Some(errs.join("\n"));
            self.say(format!("3D-Druck: {}", errs[0]), MsgKind::Error);
            return;
        }
        let settings = self.print.settings.clone();
        let prog = Arc::new(Progress::default());
        let out: JobOut = Arc::new(Mutex::new(None));
        let (p2, o2) = (prog.clone(), out.clone());
        let key = self.print_key();
        std::thread::spawn(move || {
            let r = slicer::slice(mesh, &settings, &p2).map(|sliced| {
                let beads = Arc::new(build_beads(&sliced.out.moves));
                Ready { sliced, beads, settings }
            });
            if let Ok(mut g) = o2.lock() {
                *g = Some(r);
            }
        });
        self.print.job = Some(Job { prog, out, key });
        self.print.error = None;
    }

    /// Slices on this thread (scripted demos and screenshots).
    pub fn print_slice_blocking(&mut self) {
        self.print_slice();
        while let Some(j) = &self.print.job {
            if j.out.lock().map(|g| g.is_some()).unwrap_or(true) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // collected on the next print_tick; take it now so the first frame shows it
        let ctx = egui::Context::default();
        self.print_tick(&ctx);
    }

    pub fn print_cancel(&mut self) {
        if let Some(j) = &self.print.job {
            j.prog.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Every frame: collecting a finished job (also while another tab is shown).
    pub fn print_tick(&mut self, ctx: &egui::Context) {
        // choosing any tab leaves the slicer (see appswitch)
        self.leave_tools();
        let done = self.print.job.as_ref().and_then(|j| j.out.lock().ok().and_then(|mut g| g.take()));
        if let Some(res) = done {
            let key = self.print.job.take().map(|j| j.key).unwrap_or(0);
            match res {
                Ok(r) => {
                    let st = &r.sliced.out.stats;
                    let msg = format!(
                        "3D-Druck: {} Schichten, Druckzeit {}, {:.2} m Filament ({:.1} g).",
                        st.layers,
                        gcode::fmt_time(st.time),
                        st.filament_mm / 1000.0,
                        st.grams
                    );
                    for w in &r.sliced.out.warnings {
                        self.say(format!("3D-Druck: {}", w), MsgKind::Warning);
                    }
                    if let Some(m) = support_summary(&r) {
                        self.say(format!("3D-Druck: {}", m), MsgKind::Info);
                    }
                    let auto = std::mem::take(&mut self.print.auto_support);
                    let rep = r.sliced.plan.support.clone();
                    self.say(msg, MsgKind::Success);
                    let keep = std::mem::take(&mut self.print.keep_view) && self.print.ready.as_ref().is_some_and(|o| o.sliced.plan.layers.len() == r.sliced.plan.layers.len());
                    if !keep {
                        self.print.layer_lo = 0;
                        self.print.layer_hi = usize::MAX;
                        self.print.cut = usize::MAX;
                    }
                    self.print.ready = Some(Arc::new(r));
                    self.print.ready_key = key;
                    self.print.preview = true;
                    self.print.colors = None;
                    self.print.scene = None;
                    if auto {
                        if rep.needs_support() {
                            self.say(
                                format!(
                                    "3D-Druck: Stützen automatisch – {} Baumspitze(n) unter {:.0} mm² Überhang{}.",
                                    rep.tips,
                                    rep.overhang_area,
                                    if rep.bridges > 0 { format!(", {} Brücke(n) ohne Stützen", rep.bridges) } else { String::new() }
                                ),
                                MsgKind::Success,
                            );
                        } else {
                            self.print.settings.process.support = false;
                            self.say("3D-Druck: Stützen automatisch – das Teil braucht keine Stützen, sie bleiben aus.", MsgKind::Success);
                            self.print_slice();
                        }
                    }
                }
                Err(e) => {
                    self.print.auto_support = false;
                    self.print.keep_view = false;
                    self.say(format!("3D-Druck: {}", e.lines().next().unwrap_or("")), if e.contains("abgebrochen") { MsgKind::Info } else { MsgKind::Error });
                    self.print.error = Some(e);
                }
            }
        }
        if self.print.job.is_some() {
            ctx.request_repaint();
        }
        let net = self.print.net_job.as_ref().and_then(|j| j.out.lock().ok().and_then(|mut g| g.take()).map(|r| (j.what, r)));
        if let Some((what, res)) = net {
            self.print.net_job = None;
            match &res {
                Ok(m) => self.say(format!("Drucker: {}", m), if what == NetWhat::Test { MsgKind::Info } else { MsgKind::Success }),
                Err(e) => self.say(format!("Drucker: {}", e), MsgKind::Error),
            }
            self.print.net_status = Some(res);
        }
        if self.print.net_job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Smart support: tree support with bridge detection and a threshold for the filament,
    /// then slice; if the part turns out not to need support, it is switched off again.
    fn print_auto_support(&mut self) {
        let mat = self.print.settings.filament.material;
        let q = &mut self.print.settings.process;
        q.support = true;
        q.support_style = SupportStyle::Tree;
        q.support_smart_bridges = true;
        q.support_build_plate_only = false;
        // plastics that sag or curl get support a little earlier
        q.support_threshold = match mat {
            Material::Petg | Material::PetgCf | Material::Tpu | Material::Pa | Material::PaCf | Material::Pc => 35.0,
            Material::Abs | Material::Asa | Material::Pp => 33.0,
            _ => 30.0,
        };
        q.bridge_max = match mat {
            Material::Tpu => 5.0,
            Material::Petg | Material::PetgCf | Material::Abs | Material::Asa | Material::Pp => 8.0,
            _ => 12.0,
        };
        self.print.auto_support = true;
        self.print_slice();
        if self.print.job.is_none() {
            self.print.auto_support = false;
        }
    }

    /// Runs a request to the network printer in the background.
    fn print_net(&mut self, what: NetWhat, f: impl FnOnce(&Connection) -> Result<String, String> + Send + 'static) {
        if self.print.net_job.is_some() {
            self.say("Drucker: es läuft schon eine Übertragung.", MsgKind::Warning);
            return;
        }
        let c = self.print.net.clone();
        let out: Arc<Mutex<Option<Result<String, String>>>> = Arc::new(Mutex::new(None));
        let o = out.clone();
        std::thread::spawn(move || {
            let r = f(&c);
            if let Ok(mut g) = o.lock() {
                *g = Some(r);
            }
        });
        self.print.net_status = None;
        self.print.net_job = Some(NetJob { what, out });
    }

    fn print_file_name(&self, s: &Settings) -> String {
        format!("{}_{}_{}.gcode", self.data.name, s.filament.material.code().replace(' ', ""), s.printer.model.replace(' ', ""))
    }

    /// Sends the sliced G-code to the printer on the network.
    pub fn print_send(&mut self) {
        let Some(r) = self.print.ready.clone() else { return };
        if !self.print_fresh() {
            self.say("3D-Druck: Modell oder Einstellungen wurden geändert. Bitte erst neu slicen.", MsgKind::Warning);
            return;
        }
        if self.print.net.host.trim().is_empty() {
            self.print.net_open = true;
            self.say("Drucker: zuerst die Netzwerkadresse des Druckers eintragen.", MsgKind::Info);
            return;
        }
        if r.settings.printer.flavor == Flavor::Bambu {
            self.say("Drucker: Bambu-Drucker brauchen verschlüsseltes FTPS/MQTT – bitte den G-Code exportieren und mit Bambu Studio/Handy-App senden.", MsgKind::Warning);
            return;
        }
        let name = self.print_file_name(&r.settings);
        self.say(format!("Drucker: sende „{}“ an {} …", network::safe_name(&name), self.print.net.host.trim()), MsgKind::Info);
        self.print_net(NetWhat::Send, move |c| network::send(c, &name, r.sliced.out.gcode.as_bytes()));
    }

    pub(super) fn print_set_printer(&mut self, p: Printer) {
        let s = &mut self.print.settings;
        let presets = printers::process_presets_for(&p);
        s.process = presets[self.print.quality.min(presets.len() - 1)].clone();
        s.filament.diameter = p.filament_diameter;
        s.printer = p;
        self.print.placement.center = None;
        self.fit_pending = self.tab == Tab::Print;
    }

    fn print_set_quality(&mut self, k: usize) {
        let presets = printers::process_presets_for(&self.print.settings.printer);
        let k = k.min(presets.len() - 1);
        let keep_support = self.print.settings.process.support;
        let keep_density = self.print.settings.process.infill_density;
        let keep_pattern = self.print.settings.process.infill_pattern;
        self.print.settings.process = presets[k].clone();
        self.print.settings.process.support = keep_support;
        self.print.settings.process.infill_density = keep_density;
        self.print.settings.process.infill_pattern = keep_pattern;
        self.print.quality = k;
    }

    fn print_lay_flat_auto(&mut self) {
        self.print_sync_part();
        let Some(part) = self.print.part.as_ref() else { return };
        let m = DMat3::from_cols_array(&self.print.placement.rot);
        let rotated = part.mesh.transformed(m);
        if let Some((n, _)) = rotated.flat_faces().first() {
            self.print.placement.rotate_by(smesh::lay_flat_rotation(*n));
            self.say("3D-Druck: das Teil liegt auf seiner größten ebenen Fläche.", MsgKind::Info);
        }
    }

    // ------------------------------------------------------------------ ribbon

    /// Werkzeuge ▸ Fertigung: Assembler (Montage), 3D-Druck, CNC-Fräsen and Leiterplatte.
    pub fn manufacture_group(&mut self, ui: &mut egui::Ui) {
        let free = self.editor.is_none() && self.sketch.is_none() && !self.placing();
        group(ui, "Fertigung", |ui| {
            if large(ui, Icon::FabAssembler, "Assembler", !self.busy() && self.drw.is_none() && !self.page_open(), false)
                .on_hover_text("Baugruppe mit Teilen, Schrauben und bestückten Leiterplatten zusammenbauen")
                .clicked()
            {
                self.open_assembler();
            }
            if large(ui, Icon::FabPrint, "Slicer", free, self.print.open)
                .on_hover_text("3D-Druck: das Teil für den Drucker slicen, Vorschau und G-Code")
                .clicked()
            {
                self.print_open();
            }
            if large(ui, Icon::FabCnc, "CNC", free, self.cnc.open)
                .on_hover_text("CNC-Fräsen: Werkzeugbahnen, Abtragssimulation und Kollisionsprüfung, NC-Code")
                .clicked()
            {
                self.cnc_open();
            }
            if large(ui, Icon::FabPcb, "Leiterplatte", free, self.pcb.open)
                .on_hover_text("Leiterplatten-Entwurf: Schaltplan, Platine, DRC, Gerber und 3D-Modell (KiCad-kompatibel)")
                .clicked()
            {
                self.pcb_open();
            }
            if large(ui, Icon::Mold, "Formenbau", free, self.mould.open)
                .on_hover_text("Formenbau: Schwindung, Formschräge und Hinterschnitte, Trennfläche, Kern und Kavität, Anguss und Kühlung")
                .clicked()
            {
                self.mould_open();
            }
            if large(ui, Icon::MachineCam, "Kameras", true, self.cams.open).on_hover_text("Maschinenkameras: Livebild von Druckern und Maschinen ansehen").clicked() {
                self.cams_toggle();
            }
        });
    }

    pub fn print_open(&mut self) {
        if !self.enter_tool(Tab::Print) {
            return;
        }
        self.print.open = true;
    }

    /// Neu ▸ Slicer: an empty plate with only the open part. Printer, filament and quality stay.
    pub fn print_new_project(&mut self, name: &str) {
        self.print_cancel();
        self.print.job = None;
        self.print.placement = Placement::default();
        self.print.plate.clear();
        self.print.calib_item = None;
        self.print.settings.calibration = None;
        self.print.settings.events.clear();
        self.print.settings.process.paint.clear();
        self.print.ready = None;
        self.print.preview = false;
        self.print.error = None;
        self.print.colors = None;
        self.print.scene = None;
        self.print.cam_init = false;
        self.print.project = Some((name.to_string(), self.data.name.clone()));
    }

    pub fn print_close(&mut self) {
        self.print_cancel();
        self.print.open = false;
        self.print.lay_flat_pick = false;
        self.print.paint_tool = None;
        self.tab = self.tool_back_tab(Tab::Tools);
        self.leave_tools();
    }

    pub fn print_ribbon(&mut self, ui: &mut egui::Ui) {
        let busy = self.print.busy();
        let has_part = !self.displayed().topo.polys.is_empty() || self.print.calib_item.is_some();
        // ---- Drucker
        let pname = self.print.settings.printer.name();
        let fname = self.print.settings.filament.name.clone();
        let qname = self.print.settings.process.name.clone();
        let (pr, fr, qr) = group(ui, "Drucker", |ui| {
            if large(ui, Icon::PrPrinter, "Drucker", !busy, self.print.printer_dlg.is_some()).on_hover_text("Drucker wählen, Druckbett und G-Code einstellen").clicked() {
                let sel = None;
                self.print.printer_dlg = Some(PrinterDlg { draft: self.print.settings.printer.clone(), filter: String::new(), sel });
            }
            stack(ui, |ui| {
                let a = small(ui, Icon::PrPrinter, &short(&pname, 26), !busy, false).on_hover_text("Drucker");
                let b = small(ui, Icon::PrFilament, &short(&fname, 26), !busy, false).on_hover_text("Filament");
                let c = small(ui, Icon::PrProcess, &short(&qname, 26), !busy, false).on_hover_text("Qualität (Druckprofil)");
                (a, b, c)
            })
        });
        let mut set_printer = None;
        drop_menu(ui, "pr_printer", &pr, |ui| {
            ui.set_min_width(320.0);
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                let all: Vec<Printer> = self.print.user_printers.iter().cloned().chain(printers::all_printers()).collect();
                let mut vendor = String::new();
                for p in all {
                    if p.vendor != vendor {
                        vendor = p.vendor.clone();
                        ui.label(egui::RichText::new(if vendor.is_empty() { "Eigene Drucker" } else { &vendor }).size(12.0).color(DIM_TEXT));
                    }
                    let sel = p.name() == pname;
                    if menu_row(ui, Some(Icon::PrPrinter), &format!("{}   {:.0}×{:.0}×{:.0}", p.name(), p.bed_x, p.bed_y, p.height), "", true, sel).clicked() {
                        set_printer = Some(p);
                    }
                }
            });
        });
        if let Some(p) = set_printer {
            self.print_set_printer(p);
        }
        let mut set_fil = None;
        drop_menu(ui, "pr_fil", &fr, |ui| {
            ui.set_min_width(300.0);
            egui::ScrollArea::vertical().max_height(560.0).show(ui, |ui| {
                let fils = printers::filament_presets();
                let mut groups: Vec<&str> = vec![];
                for f in &fils {
                    if !groups.contains(&f.group()) {
                        groups.push(f.group());
                    }
                }
                for g in groups {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(g).size(11.5).strong().color(LABEL));
                    for f in fils.iter().filter(|f| f.group() == g) {
                        let sel = f.name == fname;
                        let r = menu_row(ui, Some(Icon::PrFilament), &format!("{}   {:.0} °C / {:.0} °C", f.name, f.nozzle_temp, f.bed_temp), "", true, sel);
                        if r.clicked() {
                            set_fil = Some(f.clone());
                        }
                    }
                }
            });
        });
        if let Some(f) = set_fil {
            self.print_pick_filament(f);
        }
        let mut set_q = None;
        drop_menu(ui, "pr_q", &qr, |ui| {
            ui.set_min_width(260.0);
            for (k, q) in printers::process_presets_for(&self.print.settings.printer).iter().enumerate() {
                if menu_row(ui, Some(Icon::PrProcess), &q.name, "", true, k == self.print.quality).clicked() {
                    set_q = Some(k);
                }
            }
        });
        if let Some(k) = set_q {
            self.print_set_quality(k);
        }

        // ---- Druckbett
        group(ui, "Druckbett", |ui| {
            let can = has_part && !busy && !self.print.preview;
            if large(ui, Icon::PrLayFlat, "Auf Fläche\nlegen", can, self.print.lay_flat_pick).on_hover_text("Eine Fläche des Teils anklicken: sie kommt nach unten auf das Druckbett").clicked() {
                self.print.lay_flat_pick = !self.print.lay_flat_pick;
            }
            stack(ui, |ui| {
                if small(ui, Icon::PrLayFlat, "Automatisch ausrichten", can, false).on_hover_text("Die größte ebene Fläche nach unten").clicked() {
                    self.print_lay_flat_auto();
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let q = std::f64::consts::FRAC_PI_2;
                    if tiny(ui, Icon::PrRotate, "90° um X drehen", can, false, false).clicked() {
                        self.print.placement.rotate_by(DMat3::from_rotation_x(q));
                    }
                    if tiny(ui, Icon::PrRotate, "90° um Y drehen", can, false, false).clicked() {
                        self.print.placement.rotate_by(DMat3::from_rotation_y(q));
                    }
                    if tiny(ui, Icon::PrRotate, "90° um Z drehen (senkrecht)", can, false, false).clicked() {
                        self.print.placement.turn = (self.print.placement.turn + 90.0) % 360.0;
                    }
                    if tiny(ui, Icon::PrCenter, "Auf dem Druckbett zentrieren", can, false, false).clicked() {
                        self.print.placement.center = None;
                    }
                });
                if small(ui, Icon::Undo, "Ausrichtung zurücksetzen", can, false).clicked() {
                    let copies = self.print.placement.copies;
                    self.print.placement = Placement { copies, ..Default::default() };
                }
            });
            stack(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    icons::paint(ui.painter(), Rect::from_center_size(ui.cursor().min + vec2(9.0, 13.0), vec2(18.0, 18.0)), Icon::PrArrange, can);
                    ui.add_space(22.0);
                    ui.label(egui::RichText::new("Anzahl").size(12.5).color(if can { TEXT } else { DIM_TEXT }));
                    let mut n = self.print.placement.copies as f64;
                    if ui.add_enabled(can, egui::DragValue::new(&mut n).range(1.0..=64.0).speed(0.05).max_decimals(0)).changed() {
                        self.print.placement.copies = n.round() as u32;
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    icons::paint(ui.painter(), Rect::from_center_size(ui.cursor().min + vec2(9.0, 13.0), vec2(18.0, 18.0)), Icon::PrScale, can);
                    ui.add_space(22.0);
                    ui.label(egui::RichText::new("Maßstab").size(12.5).color(if can { TEXT } else { DIM_TEXT }));
                    let mut s = self.print.placement.scale * 100.0;
                    if ui.add_enabled(can, egui::DragValue::new(&mut s).range(1.0..=1000.0).speed(0.5).suffix(" %")).changed() {
                        self.print.placement.scale = s / 100.0;
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    icons::paint(ui.painter(), Rect::from_center_size(ui.cursor().min + vec2(9.0, 13.0), vec2(18.0, 18.0)), Icon::PrRotate, can);
                    ui.add_space(22.0);
                    ui.label(egui::RichText::new("Drehung").size(12.5).color(if can { TEXT } else { DIM_TEXT }));
                    let mut t = self.print.placement.turn;
                    if ui.add_enabled(can, egui::DragValue::new(&mut t).range(-360.0..=360.0).speed(0.5).suffix(" °")).changed() {
                        self.print.placement.turn = t;
                    }
                });
            });
            let n = self.print.plate.len();
            stack(ui, |ui| {
                if small(ui, Icon::PrArrange, "Teil hinzufügen", !busy && !self.print.preview, false).on_hover_text("Weitere Teile (SolidWork-Teil oder STL) mit auf dieses Druckbett legen").clicked() {
                    self.print_plate_add();
                }
                if small(ui, Icon::PrCenter, "Alle anordnen", can, false).on_hover_text("Alle Teile auf dem Druckbett nebeneinander verteilen").clicked() {
                    self.print_arrange();
                }
                let label = if n == 0 { "Keine weiteren Teile".to_string() } else { format!("{} weitere entfernen", n) };
                if small(ui, Icon::Undo, &label, n > 0 && !busy && !self.print.preview, false).on_hover_text(self.print.plate.iter().map(|i| i.name.clone()).collect::<Vec<_>>().join(", ")).clicked() {
                    self.print.plate.clear();
                    self.print.placement.center = None;
                    self.print.scene = None;
                }
            });
        });

        // ---- Stützen
        group(ui, "Stützen", |ui| {
            let mut on = self.print.settings.process.support;
            if large(ui, Icon::PrSupport, "Stützen", !busy, on).on_hover_text("Stützen unter Überhängen erzeugen").clicked() {
                on = !on;
                self.print.settings.process.support = on;
            }
            stack(ui, |ui| {
                let cur = self.print.settings.process.support_style;
                let mut style = cur;
                ui.add_enabled_ui(!busy && on, |ui| {
                    dlgkit::list("pr_rib_sstyle")
                        .width(130.0)
                        .selected_text(cur.name())
                        .show_ui(ui, |ui| {
                            for st in SupportStyle::ALL {
                                ui.selectable_value(&mut style, st, st.name()).on_hover_text(st.hint());
                            }
                        })
                        .response
                        .on_hover_text(cur.hint());
                });
                if style != cur {
                    self.print.settings.process.support_style = style;
                }
                let mut bp = self.print.settings.process.support_build_plate_only;
                if super::dlgkit::chk(ui, &mut bp, "Nur auf dem Druckbett", !busy && on) {
                    self.print.settings.process.support_build_plate_only = bp;
                }
                let brim_on = !matches!(self.print.settings.process.brim, Brim::None);
                let mut b = brim_on;
                if super::dlgkit::chk(ui, &mut b, "Rand (Brim)", !busy) {
                    self.print.settings.process.brim = if b { Brim::Outer } else { Brim::None };
                }
            });
            stack(ui, |ui| {
                let mut sb = self.print.settings.process.support_smart_bridges;
                if super::dlgkit::chk(ui, &mut sb, "Brücken erkennen", !busy && on) {
                    self.print.settings.process.support_smart_bridges = sb;
                }
                let mut sk = self.print.settings.process.skirt_loops > 0;
                if super::dlgkit::chk(ui, &mut sk, "Schürze", !busy) {
                    self.print.settings.process.skirt_loops = if sk { 1 } else { 0 };
                }
                if small(ui, Icon::PrSupport, "Automatisch", !busy && has_part, false)
                    .on_hover_text("Prüft beim Slicen die Überhänge: Stützen nur, wo das Teil sie wirklich braucht – kurze Brücken und flache Überhänge bleiben frei.")
                    .clicked()
                {
                    self.print_auto_support();
                }
            });
            stack(ui, |ui| {
                let can = has_part && !busy && !self.print.preview;
                for (kind, icon, tip) in [
                    (PaintKind::Support, Icon::PrSupport, "Über das Teil malen: hier kommen Stützen hin – auch wenn Stützen aus sind"),
                    (PaintKind::Block, Icon::Undo, "Über das Teil malen: hier nie Stützen"),
                    (PaintKind::Seam, Icon::PrRotate, "Auf die Außenwand malen: die Naht (Schichtwechsel) kommt hierhin"),
                ] {
                    let on = self.print.paint_tool == Some(kind);
                    if small(ui, icon, kind.name(), can, on).on_hover_text(tip).clicked() {
                        self.print.paint_tool = if on { None } else { Some(kind) };
                        self.print.lay_flat_pick = false;
                    }
                }
            });
            stack(ui, |ui| {
                let n = self.print.settings.process.paint.len();
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("Pinsel").size(12.5).color(TEXT));
                    ui.add(egui::DragValue::new(&mut self.print.paint_radius).range(0.5..=30.0).speed(0.1).suffix(" mm"));
                });
                if small(ui, Icon::Undo, "Letzten Strich weg", n > 0 && !busy, false).clicked() {
                    self.print_paint_undo();
                }
                if small(ui, Icon::Undo, &format!("Bemalung löschen ({})", n), n > 0 && !busy, false).clicked() {
                    self.print.settings.process.paint.clear();
                    self.print.paint_tool = None;
                }
            });
        });

        // ---- Kalibrieren
        let calib = self.print.settings.calibration.clone();
        let kr = group(ui, "Kalibrieren", |ui| {
            let r = large(ui, Icon::PrProcess, "Kalibrier-\ndruck", !busy, calib.is_some()).on_hover_text("Temperaturturm, Flussturm oder Retraktionstest – das Ergebnis landet im Filamentprofil");
            if let Some(c) = &calib {
                stack(ui, |ui| {
                    let mut pick = self.print.calib_pick.min(c.bands as usize - 1);
                    dlgkit::list("calib_band").width(130.0).selected_text(format!("Band {}: {}", pick + 1, c.label(pick))).show_ui(ui, |ui| {
                        for b in 0..c.bands as usize {
                            ui.selectable_value(&mut pick, b, format!("Band {} (von unten): {}", b + 1, c.label(b)));
                        }
                    });
                    self.print.calib_pick = pick;
                    if small(ui, Icon::PrFilament, "Ins Profil übernehmen", !busy, false).on_hover_text(c.kind.look_for()).clicked() {
                        self.print_calibrate_apply();
                    }
                    if small(ui, Icon::Undo, "Kalibrierung beenden", !busy, false).clicked() {
                        self.print_calibrate_end();
                    }
                });
            }
            r
        });
        drop_menu(ui, "pr_calib", &kr, |ui| {
            ui.set_min_width(280.0);
            for k in CalibKind::ALL {
                if menu_row(ui, Some(Icon::PrProcess), k.name(), k.what(), true, calib.as_ref().is_some_and(|c| c.kind == k)).clicked() {
                    self.print_calibrate(k);
                }
            }
        });

        // ---- Slicen
        group(ui, "Slicen", |ui| {
            let fresh = self.print_fresh();
            if busy {
                if large(ui, Icon::Close, "Abbrechen", true, false).clicked() {
                    self.print_cancel();
                }
            } else {
                let (top, more) = split(ui, Icon::PrSlice, if fresh { "Erneut\nslicen" } else { "Slicen" }, true, self.print.web_open);
                if top.on_hover_text("Das Teil in Schichten schneiden und die Druckbahnen berechnen").clicked() && has_part {
                    self.print.web_open = false;
                    self.print_slice();
                }
                drop_menu(ui, "pr_slice_more", &more, |ui| {
                    if menu_row(ui, Some(Icon::PrSlice), if fresh { "Erneut slicen" } else { "Slicen" }, "", has_part, false).clicked() {
                        self.print.web_open = false;
                        self.print_slice();
                    }
                    if menu_row(ui, Some(Icon::Globe), "Modelle herunterladen (Printables)", "", true, self.print.web_open).clicked() {
                        self.print_open_web();
                    }
                });
            }
        });

        // ---- Vorschau
        let has_result = self.print.ready.is_some();
        let mode_btn = group(ui, "Vorschau", |ui| {
            if large(ui, Icon::Extrude, "Vorbereiten", true, !self.print.preview).on_hover_text("Teil auf dem Druckbett").clicked() {
                self.print.preview = false;
            }
            if large(ui, Icon::PrPreview, "Vorschau", has_result, self.print.preview).on_hover_text("Gedrucktes Teil Schicht für Schicht").clicked() {
                self.print.preview = true;
            }
            stack(ui, |ui| {
                let m = small(ui, Icon::Appearance, &format!("Farbe: {}", self.print.mode.name()), has_result, false);
                if small(ui, Icon::PrTravel, "Leerfahrten", has_result, self.print.show_travel).clicked() {
                    self.print.show_travel = !self.print.show_travel;
                }
                if small(ui, Icon::Transparent, "Modell zeigen", has_result, self.print.show_ghost).clicked() {
                    self.print.show_ghost = !self.print.show_ghost;
                    self.print.scene = None;
                }
                m
            })
        });
        drop_menu(ui, "pr_mode", &mode_btn, |ui| {
            ui.set_min_width(220.0);
            for m in ColorMode::ALL {
                if menu_row(ui, None, m.name(), "", true, m == self.print.mode).clicked() {
                    self.print.mode = m;
                }
            }
        });

        // ---- Ausgabe
        group(ui, "Ausgabe", |ui| {
            let fresh = self.print_fresh();
            if large(ui, Icon::PrGcode, "G-Code\nexportieren", fresh && !busy, false).on_hover_text("Die G-Code-Datei für den Drucker speichern").clicked() {
                self.print_export();
            }
            let sending = self.print.net_job.as_ref().is_some_and(|j| j.what == NetWhat::Send);
            if large(ui, Icon::PrPrinter, if sending { "Wird\ngesendet …" } else { "An Drucker\nsenden" }, fresh && !busy && !sending, false)
                .on_hover_text("Den G-Code über das Netzwerk an den Drucker schicken (Klipper/Moonraker, OctoPrint, Duet) und den Druck starten")
                .clicked()
            {
                self.print_send();
            }
            if large(ui, Icon::MachineCam, "Kameras", true, self.cams.open).on_hover_text("Maschinenkameras: Livebild von Druckern und Maschinen ansehen").clicked() {
                self.cams_toggle();
            }
            stack(ui, |ui| {
                if small(ui, Icon::PrStats, "Statistik", has_result, self.print.stats_open).clicked() {
                    self.print.stats_open = !self.print.stats_open;
                }
                if small(ui, Icon::Options, "Netzwerkdrucker", true, self.print.net_open).on_hover_text("Adresse und Zugang des Druckers im Netzwerk").clicked() {
                    self.print.net_open = !self.print.net_open;
                }
                if small(ui, Icon::PrPlate, "Z-Offset", true, self.print.zoff_open).on_hover_text("Z-Offset-Assistent: Startwert, Befehle, Fehlerbilder und Testdruck für die erste Schicht").clicked() {
                    self.print.zoff_open = !self.print.zoff_open;
                }
            });
        });

        let can_save = !self.print.busy();
        self.tool_file_group(ui, crate::filetypes::SLICE, can_save);
        // ---- Schließen
        group(ui, "Schließen", |ui| {
            if large(ui, Icon::Close, "Slicer
schließen", true, false).on_hover_text("Zurück zu Werkzeuge").clicked() {
                self.print_close();
            }
        });
    }

    pub fn print_export(&mut self) {
        let Some(r) = self.print.ready.clone() else { return };
        if !self.print_fresh() {
            self.say("3D-Druck: Modell oder Einstellungen wurden geändert. Bitte erst neu slicen.", MsgKind::Warning);
            return;
        }
        let s = &r.settings;
        let name = self.print_file_name(s);
        let dir = self.work_dir();
        self.pick(super::creo::PickMode::Save, "G-Code exportieren", "G-Code (.gcode)", &["gcode"], Some(dir), &name, move |app, path| match std::fs::write(&path, r.sliced.out.gcode.as_bytes()) {
            Ok(()) => app.say(format!("G-Code gespeichert: {}", path.display()), MsgKind::Success),
            Err(e) => app.say(format!("G-Code konnte nicht gespeichert werden: {}", e), MsgKind::Error),
        });
    }

    // ------------------------------------------------------------------ settings panel

    pub fn print_panel(&mut self, ui: &mut egui::Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        ui.painter().rect_filled(r.expand2(vec2(4.0, 0.0)), 0.0, TITLE_BG);
        icons::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 16.0, r.center().y), vec2(20.0, 20.0)), Icon::PrPrinter, true);
        ui.painter().text(pos2(r.left() + 34.0, r.center().y), Align2::LEFT_CENTER, "Druckeinstellungen", FontId::proportional(14.0), TEXT);
        // search over every setting
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            let w = ui.available_width() - 8.0;
            let (fr, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
            ui.painter().rect_filled(fr, 15.0, Color32::WHITE);
            ui.painter().rect_stroke(fr, 15.0, Stroke::new(1.0_f32, if self.print.search.is_empty() { super::dlgkit::LINE } else { SEL_BORDER }), StrokeKind::Inside);
            icons::paint(ui.painter(), Rect::from_center_size(pos2(fr.left() + 16.0, fr.center().y), vec2(15.0, 15.0)), Icon::Search, true);
            let tr = Rect::from_min_max(pos2(fr.left() + 30.0, fr.top() + 3.0), pos2(fr.right() - 28.0, fr.bottom() - 3.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(tr).layout(egui::Layout::left_to_right(egui::Align::Center)));
            child.add_sized(tr.size(), egui::TextEdit::singleline(&mut self.print.search).frame(false).hint_text("Einstellung suchen … (z. B. Rückzug, Brim, Lüfter)").font(FontId::proportional(13.0)).vertical_align(egui::Align::Center));
            if !self.print.search.is_empty() {
                let cr = Rect::from_center_size(pos2(fr.right() - 15.0, fr.center().y), vec2(18.0, 18.0));
                let resp = ui.interact(cr, ui.id().with("pr_search_clear"), Sense::click());
                ui.painter().circle_filled(cr.center(), 8.0, if resp.hovered() { Color32::from_rgb(150, 156, 162) } else { Color32::from_rgb(190, 195, 200) });
                ui.painter().text(cr.center(), Align2::CENTER_CENTER, "✕", FontId::proportional(10.0), Color32::WHITE);
                if resp.on_hover_text("Suche löschen").clicked() {
                    self.print.search.clear();
                }
            }
        });
        ui.add_space(2.0);
        let busy = self.print.busy();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
                if self.print.search.trim().is_empty() {
                    self.print_panel_body(ui);
                } else {
                    self.print_search_results(ui);
                }
            });
        });
    }

    /// The panel while searching: matching settings of every tab, each under "Tab · Section".
    fn print_search_results(&mut self, ui: &mut egui::Ui) {
        let q = self.print.search.clone();
        search_begin(&q);
        search_group("Drucker");
        section(ui, "Druckbett");
        {
            let p = &mut self.print.settings.printer;
            pick(ui, "pr_plate", "Druckplatte", &mut p.plate, &Plate::ALL, |x| x.name());
        }
        search_group("Filament");
        self.print_temps(ui);
        for (k, name) in TAB_NAMES.iter().enumerate().take(EVENTS_TAB) {
            search_group(name);
            self.print_tab(ui, k);
        }
        let hits = search_hits();
        let ql = q.trim().to_lowercase();
        let events = ["pause", "filament", "wechsel", "einlegen", "kleben", "magnet", "farbe", "m600"].iter().any(|w| w.contains(&ql) || ql.contains(w));
        search_end();
        if events {
            draw_section(ui, "Pause/Wechsel");
            ui.horizontal(|ui| {
                ui.add_space(ROW_PAD);
                if ui.link("Pausen und Filamentwechsel an Schichten einfügen …").clicked() {
                    self.print.search.clear();
                    self.print.panel_tab = EVENTS_TAB;
                }
            });
        }
        if hits == 0 && !events {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(format!("Keine Einstellung zu „{}“ gefunden.", q.trim())).size(13.0).color(LABEL));
            });
        }
    }

    /// Nozzle and bed temperatures of the filament.
    fn print_temps(&mut self, ui: &mut egui::Ui) {
        section(ui, "Temperatur");
        let f = &mut self.print.settings.filament;
        num(ui, "Düse", &mut f.nozzle_temp, 150.0, 450.0, "°C", 0);
        num(ui, "Düse erste Schicht", &mut f.nozzle_temp_first, 150.0, 450.0, "°C", 0);
        num(ui, "Druckbett", &mut f.bed_temp, 0.0, 150.0, "°C", 0);
        num(ui, "Druckbett erste Schicht", &mut f.bed_temp_first, 0.0, 150.0, "°C", 0);
    }

    fn print_panel_body(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_width() - 2.0 * ROW_PAD;
        let combo_w = full - 42.0;
        let indent = |ui: &mut egui::Ui| ui.add_space(ROW_PAD - 6.0);
        // printer
        draw_section(ui, "Drucker");
        let all: Vec<Printer> = self.print.user_printers.iter().cloned().chain(printers::all_printers()).collect();
        let names: Vec<String> = all.iter().map(|p| p.name()).collect();
        let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        let cur_name = self.print.settings.printer.name();
        let cur = names.iter().position(|n| *n == cur_name).unwrap_or(usize::MAX);
        let mut shown = cur;
        let extra = format!("{} (geändert)", cur_name);
        let mut list = refs.clone();
        if cur == usize::MAX {
            list.insert(0, &extra);
            shown = 0;
        }
        ui.horizontal(|ui| {
            indent(ui);
            let before = shown;
            if super::dlgkit::combo(ui, "pr_printer_combo", combo_w, &mut shown, &list, true, Some(Icon::PrPrinter)) && shown != before {
                let k = if cur == usize::MAX { shown.wrapping_sub(1) } else { shown };
                if let Some(p) = all.get(k) {
                    self.print_set_printer(p.clone());
                }
            }
            if super::dlgkit::ibox(ui, Icon::Options, true, "Drucker bearbeiten …").clicked() {
                self.print.printer_dlg = Some(PrinterDlg { draft: self.print.settings.printer.clone(), filter: String::new(), sel: None });
            }
        });
        {
            let has_model = print_models::printer_model(&self.print.settings.printer.vendor, &self.print.settings.printer.model).is_some();
            let mut on = self.print.in_printer;
            if flag(ui, "3D-Drucker", &mut on) {
                self.print.in_printer = on;
                self.fit_pending = true;
            }
            if self.print.in_printer && !has_model {
                note(ui, "Für diesen Drucker gibt es noch kein 3D-Modell – das Teil steht auf der Druckplatte.");
            }
            let p = &mut self.print.settings.printer;
            if pick(ui, "pr_plate", "Druckplatte", &mut p.plate, &Plate::ALL, |x| x.name()) {
                // a plate model of another kind no longer fits
                if print_models::plate(&p.plate_model).is_some_and(|a| a.kind != p.plate) {
                    p.plate_model.clear();
                }
            }
            plate_model_pick(ui, p);
            let info = format!("{:.0} × {:.0} × {:.0} mm · Düse {:.2} mm · {}", p.bed_x, p.bed_y, p.height, p.nozzle, p.flavor.name());
            note(ui, &info);
        }
        {
            // the nozzle: what it is made of, swapped in the nozzle dialog
            let kind = self.print.settings.printer.nozzle_kind;
            let bad = self.print.settings.nozzle_mismatch();
            let open = row(ui, "Nozzle", 180.0, |ui| {
                let text = egui::RichText::new(format!("{}  …", kind.name())).size(12.5).color(if bad { Color32::from_rgb(190, 40, 30) } else { TEXT });
                ui.add_sized(vec2(180.0, CTRL_H), egui::Button::new(text)).on_hover_text("Nozzle wechseln").clicked()
            });
            if open {
                self.print_nozzle_open();
            }
            if bad && !searching() {
                ui.horizontal(|ui| {
                    indent(ui);
                    ui.label(egui::RichText::new(format!("⚠ {}.", NOZZLE_MISMATCH)).size(12.5).color(Color32::from_rgb(190, 40, 30)));
                });
            }
        }
        // filament: preset and colour in one row
        draw_section(ui, "Filament");
        let fils = printers::filament_presets();
        let fnames: Vec<&str> = fils.iter().map(|f| f.name.as_str()).collect();
        let mut fi = fils.iter().position(|f| f.name == self.print.settings.filament.name).unwrap_or(0);
        ui.horizontal(|ui| {
            indent(ui);
            if super::dlgkit::combo(ui, "pr_fil_combo", combo_w, &mut fi, &fnames, true, Some(Icon::PrFilament)) {
                self.print_pick_filament(fils[fi].clone());
            }
            let official: Vec<(String, [u8; 3])> = self.print.settings.filament.line().map(|l| super::filament_swap::line_variants(l).into_iter().map(|v| (v.color.clone(), v.hex[0])).collect()).unwrap_or_default();
            if let Some((c, swatch)) = color_button(ui, "pr_fil_color", self.print.settings.filament.color, "Filamentfarbe", &official) {
                self.print_pick_color(c, swatch);
            }
        });
        self.print_temps(ui);
        // process
        draw_section(ui, "Druckprofil");
        let presets = printers::process_presets_for(&self.print.settings.printer);
        let qn: Vec<&str> = presets.iter().map(|q| q.name.as_str()).collect();
        let mut q = self.print.quality.min(qn.len() - 1);
        ui.horizontal(|ui| {
            indent(ui);
            if super::dlgkit::combo(ui, "pr_q_combo", combo_w, &mut q, &qn, true, Some(Icon::PrProcess)) {
                self.print_set_quality(q);
            }
            if super::dlgkit::ibox(ui, Icon::Undo, true, "Profil zurücksetzen (Stützen und Füllung bleiben)").clicked() {
                self.print_set_quality(q);
            }
        });
        ui.add_space(8.0);
        // tabs: a segmented control, two even rows
        ui.horizontal(|ui| {
            indent(ui);
            let cols = 3;
            let rows = TAB_NAMES.len().div_ceil(cols);
            let (area, _) = ui.allocate_exact_size(vec2(full + 12.0 - 12.0, 30.0 * rows as f32), Sense::hover());
            let p = ui.painter().clone();
            p.rect_filled(area, 6.0, Color32::from_rgb(234, 237, 240));
            let cw = area.width() / cols as f32;
            for (k, t) in TAB_NAMES.iter().enumerate() {
                let (row_i, col) = (k / cols, k % cols);
                let cell = Rect::from_min_size(pos2(area.left() + col as f32 * cw, area.top() + row_i as f32 * 30.0), vec2(cw, 30.0)).shrink(2.0);
                let resp = ui.interact(cell, ui.id().with(("pr_tab", k)), Sense::click());
                let sel = self.print.panel_tab == k;
                if sel {
                    p.rect_filled(cell, 5.0, Color32::WHITE);
                    p.rect_stroke(cell, 5.0, Stroke::new(1.0_f32, Color32::from_rgb(208, 213, 218)), StrokeKind::Inside);
                } else if resp.hovered() {
                    p.rect_filled(cell, 5.0, Color32::from_rgb(244, 246, 248));
                }
                let g = p.layout_no_wrap(t.to_string(), FontId::proportional(12.5), if sel { TEXT } else { LABEL });
                let tw = g.size().x;
                p.with_clip_rect(cell.shrink(2.0)).galley(pos2(cell.center().x - tw.min(cell.width() - 4.0) / 2.0, cell.center().y - g.size().y / 2.0), g, TEXT);
                if sel {
                    p.line_segment([pos2(cell.center().x - 10.0, cell.bottom() - 2.0), pos2(cell.center().x + 10.0, cell.bottom() - 2.0)], Stroke::new(2.0_f32, super::themes::accent()));
                }
                if resp.clicked() {
                    self.print.panel_tab = k;
                }
            }
        });
        self.print_tab(ui, self.print.panel_tab);
        ui.add_space(10.0);
        let errs = self.print.settings.validate();
        for e in errs {
            ui.horizontal(|ui| {
                ui.add_space(ROW_PAD);
                ui.add(egui::Label::new(egui::RichText::new(e).size(12.5).color(Color32::from_rgb(200, 40, 30))).wrap());
            });
        }
    }

    /// The settings of one tab (also used, filtered, for the search results).
    fn print_tab(&mut self, ui: &mut egui::Ui, tab: usize) {
        let n = self.print.settings.printer.nozzle;
        let q = &mut self.print.settings.process;
        match tab {
            0 => {
                section(ui, "Schichthöhe");
                num(ui, "Schichthöhe", &mut q.layer_height, 0.04, n * 0.85, "mm", 2);
                num(ui, "Erste Schicht", &mut q.first_layer_height, 0.04, n * 0.9, "mm", 2);
                section(ui, "Linienbreite");
                for (l, v) in [
                    ("Standard", &mut q.line_width),
                    ("Erste Schicht", &mut q.first_layer_width),
                    ("Außenwand", &mut q.outer_wall_width),
                    ("Innenwand", &mut q.inner_wall_width),
                    ("Obere Fläche", &mut q.top_width),
                    ("Massive Füllung", &mut q.solid_width),
                    ("Füllung", &mut q.sparse_width),
                    ("Stützen", &mut q.support_width),
                ] {
                    num(ui, l, v, n * 0.6, n * 2.5, "mm", 2);
                }
                section(ui, "Naht");
                pick(ui, "pr_seam", "Nahtposition", &mut q.seam, &Seam::ALL, |x| x.name());
                pct(ui, "Nahtlücke (Düse)", &mut q.seam_gap, 0.0, 0.5);
                section(ui, "Genauigkeit");
                num(ui, "Elefantenfuß-Ausgleich", &mut q.elephant_foot, 0.0, 1.0, "mm", 2);
                num(ui, "Auflösung", &mut q.resolution, 0.001, 0.1, "mm", 3);
                section(ui, "Glätten");
                pick(ui, "pr_iron", "Glätten", &mut q.ironing, &Ironing::ALL, |x| x.name());
                pct(ui, "Fluss", &mut q.ironing_flow, 0.01, 0.5);
                num(ui, "Linienabstand", &mut q.ironing_spacing, 0.05, 1.0, "mm", 2);
                section(ui, "Fuzzy Skin");
                pick(ui, "pr_fuzzy", "Fuzzy Skin", &mut q.fuzzy, &Fuzzy::ALL, |x| x.name());
                num(ui, "Dicke", &mut q.fuzzy_thickness, 0.05, 2.0, "mm", 2);
                num(ui, "Punktabstand", &mut q.fuzzy_point_dist, 0.1, 5.0, "mm", 2);
                section(ui, "Überhänge");
                flag(ui, "Überhangwände erkennen (langsamer, mehr Lüfter)", &mut q.detect_overhang_wall);
            }
            1 => {
                section(ui, "Wände");
                int(ui, "Wandlinien", &mut q.wall_loops, 1, 20, "");
                pick(ui, "pr_order", "Reihenfolge", &mut q.wall_order, &WallOrder::ALL, |x| x.name());
                flag(ui, "Nur eine Wand auf oberen Flächen", &mut q.only_one_wall_top);
                section(ui, "Obere und untere Schichten");
                int(ui, "Obere Schichten", &mut q.top_layers, 0, 50, "");
                int(ui, "Untere Schichten", &mut q.bottom_layers, 0, 50, "");
                pick(ui, "pr_top", "Muster oben", &mut q.top_pattern, &InfillPattern::SOLID, |x| x.name());
                pick(ui, "pr_bot", "Muster unten", &mut q.bottom_pattern, &InfillPattern::SOLID, |x| x.name());
                pick(ui, "pr_solid", "Massive Füllung", &mut q.solid_pattern, &InfillPattern::SOLID, |x| x.name());
                section(ui, "Füllung");
                pct(ui, "Fülldichte", &mut q.infill_density, 0.0, 1.0);
                pick(ui, "pr_inf", "Füllmuster", &mut q.infill_pattern, &InfillPattern::SPARSE, |x| x.name());
                num(ui, "Füllwinkel", &mut q.infill_angle, -180.0, 180.0, "°", 0);
                pct(ui, "Überlappung mit Wänden", &mut q.infill_overlap, 0.0, 1.0);
                num(ui, "Kleinste Füllfläche", &mut q.min_sparse_area, 0.0, 500.0, "mm²", 0);
                flag(ui, "Fülllinien verbinden", &mut q.infill_combine_connect);
                section(ui, "Sondermodus");
                flag(ui, "Spiralvase (eine Wand, durchgehend steigend)", &mut q.spiral_vase);
            }
            2 => {
                section(ui, "Erste Schicht");
                num(ui, "Erste Schicht", &mut q.first_layer_speed, 1.0, 1000.0, "mm/s", 0);
                num(ui, "Füllung erste Schicht", &mut q.first_layer_infill_speed, 1.0, 1000.0, "mm/s", 0);
                num(ui, "Leerfahrt erste Schicht", &mut q.first_layer_travel_speed, 1.0, 2000.0, "mm/s", 0);
                int(ui, "Langsame Schichten", &mut q.slow_down_layers, 0, 20, "");
                section(ui, "Weitere Schichten");
                for (l, v) in [
                    ("Außenwand", &mut q.outer_wall_speed),
                    ("Innenwand", &mut q.inner_wall_speed),
                    ("Füllung", &mut q.sparse_speed),
                    ("Massive Füllung", &mut q.solid_speed),
                    ("Obere Fläche", &mut q.top_speed),
                    ("Brücken", &mut q.bridge_speed),
                    ("Überhänge", &mut q.overhang_speed),
                    ("Stützen", &mut q.support_speed),
                    ("Stützen-Schnittstelle", &mut q.interface_speed),
                    ("Glätten", &mut q.ironing_speed),
                    ("Schürze und Rand", &mut q.skirt_speed),
                    ("Leerfahrt", &mut q.travel_speed),
                ] {
                    num(ui, l, v, 1.0, 2000.0, "mm/s", 0);
                }
                section(ui, "Beschleunigung");
                for (l, v) in [
                    ("Standard", &mut q.default_accel),
                    ("Außenwand", &mut q.outer_wall_accel),
                    ("Obere Fläche", &mut q.top_accel),
                    ("Erste Schicht", &mut q.first_layer_accel),
                    ("Leerfahrt", &mut q.travel_accel),
                ] {
                    num(ui, l, v, 10.0, 100000.0, "mm/s²", 0);
                }
            }
            3 => {
                section(ui, "Stützen");
                flag(ui, "Stützen erzeugen", &mut q.support);
                flag(ui, "Nur auf dem Druckbett", &mut q.support_build_plate_only);
                num(ui, "Überhangwinkel", &mut q.support_threshold, 1.0, 89.0, "°", 0);
                num(ui, "Abstand oben (Z)", &mut q.support_top_z, 0.0, 2.0, "mm", 2);
                num(ui, "Abstand unten (Z)", &mut q.support_bottom_z, 0.0, 2.0, "mm", 2);
                num(ui, "Abstand zum Teil (XY)", &mut q.support_xy, 0.0, 5.0, "mm", 2);
                num(ui, "Linienabstand", &mut q.support_spacing, 0.5, 10.0, "mm", 1);
                num(ui, "Winkel", &mut q.support_angle, -90.0, 90.0, "°", 0);
                int(ui, "Schnittstellen-Schichten", &mut q.interface_layers, 0, 10, "");
                num(ui, "Schnittstellen-Abstand", &mut q.interface_spacing, 0.1, 5.0, "mm", 2);
                flag(ui, "Kleine Überhänge weglassen", &mut q.support_remove_small);
                pick(ui, "pr_sstyle", "Art", &mut q.support_style, &SupportStyle::ALL, |x| x.name());
                note(ui, q.support_style.hint());
                if !q.support_style.branched() {
                    pick(ui, "pr_spattern", "Muster", &mut q.support_pattern, &SupportPattern::ALL, |x| x.name());
                }
                if q.support_style == SupportStyle::Pillars {
                    num(ui, "Säulenbreite", &mut q.support_pillar_size, 1.0, 15.0, "mm", 1);
                }
                section(ui, "Intelligente Stützen");
                flag(ui, "Brücken ohne Stützen drucken", &mut q.support_smart_bridges);
                num(ui, "Längste Brücke", &mut q.bridge_max, 0.0, 100.0, "mm", 1);
                if q.support_style.is_tree() {
                    section(ui, "Baumstützen");
                    num(ui, "Astneigung", &mut q.tree_angle, 5.0, 75.0, "°", 0);
                    num(ui, "Spitzendurchmesser", &mut q.tree_tip_diameter, 0.4, 5.0, "mm", 2);
                    num(ui, "Stammdurchmesser", &mut q.tree_trunk_diameter, 1.0, 30.0, "mm", 1);
                }
                if let Some(m) = self.print.ready.as_ref().and_then(|r| support_summary(r)) {
                    ui.add_space(4.0);
                    note(ui, &m);
                }
            }
            4 => {
                section(ui, "Schürze");
                int(ui, "Schürzen-Linien", &mut q.skirt_loops, 0, 20, "");
                num(ui, "Abstand", &mut q.skirt_distance, 0.0, 50.0, "mm", 1);
                int(ui, "Höhe (Schichten)", &mut q.skirt_height, 1, 100, "");
                section(ui, "Rand (Brim)");
                pick(ui, "pr_brim", "Rand", &mut q.brim, &Brim::ALL, |x| x.name());
                num(ui, "Breite", &mut q.brim_width, 0.0, 50.0, "mm", 1);
                num(ui, "Abstand zum Teil", &mut q.brim_gap, 0.0, 2.0, "mm", 2);
            }
            5 => {
                let f = &mut self.print.settings.filament;
                section(ui, "Bauteillüfter");
                pct(ui, "Mindestens", &mut f.fan_min, 0.0, 1.0);
                pct(ui, "Höchstens", &mut f.fan_max, 0.0, 1.0);
                pct(ui, "Überhänge und Brücken", &mut f.overhang_fan, 0.0, 1.0);
                int(ui, "Aus für die ersten Schichten", &mut f.fan_off_layers, 0, 20, "");
                flag(ui, "Lüfter immer an", &mut f.fan_always_on);
                num(ui, "Mehr Lüfter unter Schichtzeit", &mut f.fan_cooling_layer_time, 0.0, 600.0, "s", 0);
                section(ui, "Verlangsamen");
                flag(ui, "Für die Schichtkühlung verlangsamen", &mut f.slow_down_for_layer_cooling);
                num(ui, "Mindest-Schichtzeit", &mut f.slow_down_layer_time, 0.0, 120.0, "s", 0);
                num(ui, "Mindestgeschwindigkeit", &mut f.slow_down_min_speed, 1.0, 200.0, "mm/s", 0);
                section(ui, "Material");
                num(ui, "Max. Volumenstrom", &mut f.max_volumetric, 0.5, 100.0, "mm³/s", 1);
                pct(ui, "Flussrate", &mut f.flow_ratio, 0.5, 1.5);
                num(ui, "Dichte", &mut f.density, 0.5, 3.0, "g/cm³", 2);
                num(ui, "Preis", &mut f.cost, 0.0, 1000.0, "€/kg", 2);
                num(ui, "Durchmesser", &mut f.diameter, 1.0, 3.5, "mm", 2);
            }
            7 => {
                self.print_advanced_tab(ui);
                self.print_advanced_report(ui);
            }
            8 => self.print_events_panel(ui),
            _ => {
                section(ui, "Brücken");
                pct(ui, "Brückenfluss", &mut q.bridge_flow, 0.5, 1.5);
                section(ui, "Rückzug");
                flag(ui, "Kein Rückzug innerhalb der Füllung", &mut q.reduce_infill_retraction);
                let p = &mut self.print.settings.printer;
                num(ui, "Rückzugslänge", &mut p.retract_length, 0.0, 15.0, "mm", 2);
                num(ui, "Rückzugsgeschwindigkeit", &mut p.retract_speed, 1.0, 200.0, "mm/s", 0);
                num(ui, "Z-Sprung", &mut p.z_hop, 0.0, 5.0, "mm", 2);
                num(ui, "Kleinste Fahrt mit Rückzug", &mut p.retract_min_travel, 0.0, 20.0, "mm", 1);
                flag(ui, "Rückzug beim Schichtwechsel", &mut p.retract_on_layer_change);
                flag(ui, "Abwischen beim Rückzug", &mut p.wipe);
                num(ui, "Abwischstrecke", &mut p.wipe_distance, 0.0, 10.0, "mm", 1);
            }
        }
    }

    // ------------------------------------------------------------------ Printables

    pub fn print_open_web(&mut self) {
        self.print.web_open = true;
        self.print.web_status = "Modell auf Printables suchen, Datei herunterladen – sie wird gleich zum Slicen geladen.".into();
    }

    /// The toolbar above the web view; the view itself is a native layer placed in `print_web_sync`.
    fn print_web_viewport(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        let (rect, _) = ui.allocate_exact_size(full.size(), Sense::hover());
        let bar = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + 40.0));
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, Color32::from_rgb(246, 247, 249));
        p.rect_filled(bar, 0.0, Color32::from_rgb(236, 239, 242));
        p.line_segment([bar.left_bottom(), bar.right_bottom()], Stroke::new(1.0_f32, BORDER));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bar.shrink2(vec2(8.0, 5.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let ui = &mut child;
        ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
        let nav = |ui: &mut egui::Ui, t: &str, tip: &str| ui.add_sized(vec2(30.0, 28.0), egui::Button::new(egui::RichText::new(t).size(15.0))).on_hover_text(tip).clicked();
        let (title, loading) = self.print.web.as_ref().and_then(|w| w.shared.lock().ok().map(|s| (s.title.clone(), s.loading))).unwrap_or_default();
        if nav(ui, "←", "Zurück") {
            if let Some(w) = &self.print.web {
                w.back();
            }
        }
        if nav(ui, "→", "Vorwärts") {
            if let Some(w) = &self.print.web {
                w.forward();
            }
        }
        if nav(ui, if loading { "✕" } else { "⟳" }, "Neu laden") {
            if let Some(w) = &self.print.web {
                w.reload();
            }
        }
        if nav(ui, "⌂", "Printables-Startseite") {
            if let Some(w) = &self.print.web {
                w.load(super::webview::PRINTABLES);
            }
        }
        ui.add_space(6.0);
        let mut import = None;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add_sized(vec2(96.0, 28.0), egui::Button::new("Schließen")).on_hover_text("Zurück zum Druckbett").clicked() {
                self.print.web_open = false;
            }
            // downloaded models, newest first
            for f in self.print.web_files.iter().rev().take(4) {
                let n = f.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                let b = egui::Button::new(egui::RichText::new(format!("⬇ {}", short(&n, 22))).size(12.5)).fill(super::themes::tint(Color32::from_rgb(222, 240, 214)));
                if ui.add(b).on_hover_text(format!("{} laden und slicen", n)).clicked() {
                    import = Some(f.clone());
                }
            }
            let shown = if title.is_empty() { "Printables".to_string() } else { title.clone() };
            let w = ui.available_width();
            ui.add_sized(vec2(w, 28.0), egui::Label::new(egui::RichText::new(shown).size(13.0).color(TEXT)).truncate());
        });
        // status under the bar, behind the view (visible while it loads or without a web view)
        let body = Rect::from_min_max(pos2(rect.left(), bar.bottom() + 1.0), rect.max);
        p.text(body.center(), Align2::CENTER_CENTER, &self.print.web_status, FontId::proportional(14.0), Color32::from_rgb(110, 116, 124));
        self.print.web_rect = Some(body);
        if let Some(f) = import {
            self.print_import_model(&f);
        }
    }

    /// Every frame (from `update`, which has the window): creates, places or hides the web view
    /// and picks up finished downloads.
    pub fn print_web_sync(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let want = self.print.web_open && self.tab == Tab::Print && !self.creo.home && !self.page_open() && !self.drawing_active();
        if want && self.print.web.is_none() {
            let dir = self.work_dir.join("Printables");
            // FREO_WEB_URL: another start page (tests of the download path)
            let url = std::env::var("FREO_WEB_URL").unwrap_or_else(|_| super::webview::PRINTABLES.to_string());
            match super::webview::Web::new(frame, &url, dir) {
                Ok(w) => self.print.web = Some(w),
                Err(e) => {
                    self.print.web_open = false;
                    self.say(format!("3D-Druck: {}", e), MsgKind::Info);
                    return;
                }
            }
        }
        let Some(w) = self.print.web.as_mut() else { return };
        // native views cover egui: step aside for menus and the slicer's dialogs
        let covered = ctx.memory(|m| m.any_popup_open()) || self.print.printer_dlg.is_some() || self.print.zoff_open || self.print.net_open || self.print.stats_open;
        match self.print.web_rect {
            Some(r) if want && !covered => {
                let z = ctx.zoom_factor();
                w.place(r.left() * z, r.top() * z, r.width() * z, r.height() * z);
            }
            _ => w.show(false),
        }
        let (done, started, failed) = w.poll();
        for n in started {
            self.print.web_status = format!("Lade {} herunter …", n);
            self.say(format!("Printables: lade {} herunter …", n), MsgKind::Info);
        }
        for n in failed {
            self.say(format!("Printables: Download von {} fehlgeschlagen.", n), MsgKind::Error);
        }
        let mut fresh = vec![];
        for f in done {
            match slicer::modelfile::prepare(&f) {
                Ok(files) => fresh.extend(files),
                Err(e) => self.say(format!("Printables: {}", e), MsgKind::Warning),
            }
        }
        if fresh.is_empty() {
            return;
        }
        self.print.web_files.extend(fresh.iter().cloned());
        if fresh.len() == 1 {
            self.print_import_model(&fresh[0]);
        } else {
            self.print.web_status = format!("{} Modelle heruntergeladen – oben rechts eins zum Slicen wählen.", fresh.len());
            self.say(format!("Printables: {} Modelle im Archiv – oben rechts eins zum Slicen wählen.", fresh.len()), MsgKind::Info);
        }
        ctx.request_repaint();
    }

    /// Opens a downloaded model as the part, back on the build plate, and slices it.
    pub fn print_import_model(&mut self, path: &std::path::Path) {
        let path = path.to_path_buf();
        self.discard_then(move |app| app.print_take_model(&path));
    }

    fn print_take_model(&mut self, path: &std::path::Path) {
        self.open_neutral(path);
        if self.data.features.is_empty() {
            return;
        }
        self.tab = Tab::Print;
        self.print.open = true;
        self.print.web_open = false;
        self.print.placement = Placement::default();
        self.print.preview = false;
        self.fit_pending = true;
        self.print_slice();
    }

    // ------------------------------------------------------------------ layer events

    /// Layers in the slice, once there is one.
    fn print_layer_count(&self) -> Option<usize> {
        self.print.ready.as_ref().map(|r| r.sliced.plan.layers.len())
    }

    /// Adds the draft event before each of the layers (0-based) and re-slices.
    fn print_add_events(&mut self, kind: EventKind, layers: &[usize]) {
        let d = self.print.ev_draft.clone();
        let mut n = 0;
        for &l in layers {
            if l == 0 || self.print.settings.events.iter().any(|e| e.layer == l && e.kind == kind) {
                continue;
            }
            self.print.settings.events.push(LayerEvent { layer: l, kind, ..d.clone() });
            n += 1;
        }
        if n > 0 {
            let at: Vec<String> = layers.iter().map(|l| (l + 1).to_string()).collect();
            self.say(format!("3D-Druck: {} vor Schicht {} eingefügt.", kind.name(), at.join(", ")), MsgKind::Info);
            self.print_events_changed();
        }
    }

    fn print_events_changed(&mut self) {
        self.print.settings.events.sort_by_key(|e| e.layer);
        if self.print.ready.is_some() && !self.print.busy() {
            self.print.keep_view = true;
            self.print_slice();
        }
    }

    fn print_events_panel(&mut self, ui: &mut egui::Ui) {
        let nl = self.print_layer_count();
        let cur = nl.map(|nl| (self.print.layer_hi.min(nl.saturating_sub(1)), self.print.layer_lo.min(self.print.layer_hi.min(nl.saturating_sub(1)))));
        section(ui, "Neu einfügen");
        let mut kind = self.print.ev_draft.kind;
        if pick(ui, "pr_ev_kind", "Art", &mut kind, &EventKind::ALL, |k| k.name()) {
            self.print.ev_draft.kind = kind;
            self.print.ev_draft.minutes = LayerEvent::default_minutes(kind);
        }
        let layers = &mut self.print.ev_layers;
        if row(ui, "Vor Schicht", 180.0, |ui| ui.add_sized(vec2(180.0, CTRL_H), egui::TextEdit::singleline(layers).hint_text("z. B. 12, 30-32").vertical_align(egui::Align::Center)).changed()) {
            self.print.ev_error = None;
        }
        if let Some((hi, lo)) = cur {
            let mut set = None;
            row(ui, "Aus der Vorschau", 180.0, |ui| {
                if lo != hi && ui.add_sized(vec2(88.0, CTRL_H), egui::Button::new(format!("{}, {}", lo + 1, hi + 1))).on_hover_text("Die Schichten an beiden Reglern").clicked() {
                    set = Some(format!("{}, {}", lo + 1, hi + 1));
                }
                if ui.add_sized(vec2(88.0, CTRL_H), egui::Button::new(format!("Schicht {}", hi + 1))).on_hover_text("Die Schicht am oberen Regler").clicked() {
                    set = Some((hi + 1).to_string());
                }
                false
            });
            if let Some(t) = set {
                self.print.ev_layers = t;
                self.print.ev_error = None;
            }
        }
        match self.print.ev_draft.kind {
            EventKind::FilamentChange => {
                let cur_c = self.print.ev_draft.color;
                let mut picked = None;
                row(ui, "Neue Farbe", 180.0, |ui| {
                    picked = color_button(ui, "pr_ev_color", cur_c, "Farbe des neuen Filaments", &[]).map(|c| c.0);
                    false
                });
                if let Some(c) = picked {
                    self.print.ev_draft.color = c;
                }
            }
            EventKind::Custom => {
                ui.horizontal(|ui| {
                    ui.add_space(ROW_PAD);
                    ui.add(egui::TextEdit::multiline(&mut self.print.ev_draft.gcode).code_editor().hint_text("G-Code, z. B. M104 S220 – Platzhalter [layer_num], [layer_z]").desired_rows(3).desired_width(ui.available_width() - ROW_PAD));
                });
            }
            EventKind::Pause => {}
        }
        if self.print.ev_draft.kind != EventKind::Custom {
            let hint = if self.print.ev_draft.kind == EventKind::Pause { "Magnete einlegen" } else { "Filament wechseln" };
            let note_t = &mut self.print.ev_draft.note;
            row(ui, "Hinweis am Display", 180.0, |ui| {
                ui.add_sized(vec2(180.0, CTRL_H), egui::TextEdit::singleline(note_t).hint_text(hint).vertical_align(egui::Align::Center));
                false
            });
        }
        num(ui, "Geschätzte Dauer", &mut self.print.ev_draft.minutes, 0.0, 600.0, "min", 1);
        let hint = match self.print.ev_draft.kind {
            EventKind::FilamentChange => "Der Druck hält vor der Schicht an, fährt zur Seite und wartet. Ab dieser Schicht wird mit dem neuen Filament gedruckt. Den Befehl legt der Drucker fest (Drucker bearbeiten → Pause und Filamentwechsel).",
            EventKind::Pause => "Für Einlegeteile (Magnete, Muttern, Elektronik) oder zum Einkleben die erste Schicht wählen, die den Hohlraum schließt: der Druck hält davor an, der Hohlraum ist offen.",
            EventKind::Custom => "Wird vor der Schicht ausgeführt, nachdem der Kopf angehoben und zur Seite gefahren ist.",
        };
        note(ui, hint);
        ui.add_space(6.0);
        let mut add = false;
        ui.horizontal(|ui| {
            ui.add_space(ROW_PAD);
            add = super::dlgkit::btn(ui, "Einfügen", 120.0, 1);
        });
        if add {
            match parse_layers(&self.print.ev_layers, nl) {
                Ok(ls) => {
                    self.print.ev_error = None;
                    let kind = self.print.ev_draft.kind;
                    self.print_add_events(kind, &ls);
                }
                Err(e) => self.print.ev_error = Some(e),
            }
        }
        if let Some(e) = self.print.ev_error.clone() {
            ui.horizontal(|ui| {
                ui.add_space(ROW_PAD);
                ui.add(egui::Label::new(egui::RichText::new(e).size(12.0).color(Color32::from_rgb(200, 40, 30))).wrap());
            });
        }
        if nl.is_none() {
            note(ui, "Tipp: nach dem Slicen in der Vorschau den Schichtregler mit der rechten Maustaste anklicken.");
        }
        // the list
        section(ui, &format!("Geplant ({})", self.print.settings.events.len()));
        if self.print.settings.events.is_empty() {
            note(ui, "Noch keine Pausen oder Filamentwechsel.");
            return;
        }
        let zs: Vec<f64> = self.print.ready.as_ref().map(|r| r.sliced.plan.layers.iter().map(|l| l.z).collect()).unwrap_or_default();
        let mut remove = None;
        let mut show = None;
        for (i, e) in self.print.settings.events.iter().enumerate() {
            let bg = ui.painter().add(egui::Shape::Noop);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
            if ui.rect_contains_pointer(r) {
                ui.painter().set(bg, egui::Shape::rect_filled(r, 3.0, Color32::from_rgb(241, 245, 249)));
            }
            let p = ui.painter();
            let dot = Rect::from_center_size(pos2(r.left() + ROW_PAD + 7.0, r.center().y), vec2(14.0, 14.0));
            p.rect_filled(dot, 4.0, event_color(e));
            p.rect_stroke(dot, 4.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
            let what = match e.kind {
                EventKind::FilamentChange => "Filamentwechsel",
                EventKind::Pause => "Pause",
                EventKind::Custom => "Eigener G-Code",
            };
            let x = dot.right() + 10.0;
            let clip = Rect::from_min_max(pos2(x, r.top()), pos2(r.right() - 110.0, r.bottom()));
            let z = zs.get(e.layer).map(|z| format!(" · Z {:.2} mm", z)).unwrap_or_default();
            p.with_clip_rect(clip).text(pos2(x, r.top() + 12.0), Align2::LEFT_CENTER, format!("{} vor Schicht {}", what, e.layer + 1), FontId::proportional(13.0), TEXT);
            let mut sub = z.trim_start_matches(" · ").to_string();
            if e.minutes > 0.0 {
                sub.push_str(&format!("{}{} min", if sub.is_empty() { "" } else { " · " }, template_num(e.minutes)));
            }
            if !e.note.trim().is_empty() && e.kind != EventKind::Custom {
                sub.push_str(&format!(" · {}", short(e.note.trim(), 28)));
            }
            p.with_clip_rect(clip).text(pos2(x, r.top() + 29.0), Align2::LEFT_CENTER, sub, FontId::proportional(11.5), Color32::from_rgb(128, 134, 140));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(r.right() - 110.0, r.top()), pos2(r.right() - ROW_PAD, r.bottom()))).layout(egui::Layout::right_to_left(egui::Align::Center)));
            if child.add_sized(vec2(26.0, CTRL_H), egui::Button::new("✕")).on_hover_text("Entfernen").clicked() {
                remove = Some(i);
            }
            if !zs.is_empty() && child.add_sized(vec2(62.0, CTRL_H), egui::Button::new("Zeigen")).on_hover_text("Die Vorschau so, wie der Druck an dieser Stelle aussieht").clicked() {
                show = Some(e.layer);
            }
        }
        if let Some(l) = show {
            self.print.preview = true;
            self.print.layer_hi = l.saturating_sub(1);
            self.print.layer_lo = self.print.layer_lo.min(self.print.layer_hi);
            self.print.cut = usize::MAX;
        }
        if let Some(i) = remove {
            self.print.settings.events.remove(i);
            self.print_events_changed();
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(ROW_PAD);
            if ui.button("Alle entfernen").clicked() {
                self.print.settings.events.clear();
                self.print_events_changed();
            }
        });
    }

    // ------------------------------------------------------------------ viewport

    fn print_scene(&mut self) -> (Arc<Scene>, usize) {
        let s = self.print.settings.clone();
        let p = &s.printer;
        let preview = self.print.preview && self.print.ready.is_some();
        let ready_id = self.print.ready.as_ref().map(|r| Arc::as_ptr(r) as usize).unwrap_or(0);
        let key = hash_of(&[
            &format!("{:?}{}{}{}{:?}{:?}", p.shape, p.bed_x, p.bed_y, p.height, s.filament.color, p.plate),
            &format!("{}|{}|{}|{}", self.print.in_printer, p.vendor, p.model, p.plate_model),
            &serde_json::to_string(&self.print.placement).unwrap_or_default(),
            &self.print.part.as_ref().map(|x| x.gen).unwrap_or(0).to_string(),
            &format!("{}{}{}", ready_id, preview, self.print.show_ghost),
            &self.print_plate_key(),
        ]);
        if let Some((k, sc, pf)) = &self.print.scene {
            if *k == key {
                return (sc.clone(), *pf);
            }
        }
        let gen = self.print.next_gen();
        let (bx, by) = p.bed_size();
        let mut sc = Scene { gen, ..Default::default() };
        // the printer's and the plate's 3D models (assets), when there are
        let printer_model = if self.print.in_printer { print_models::printer_model(&p.vendor, &p.model).and_then(|f| print_models::load(&f).ok()) } else { None };
        let plate_asset = if matches!(p.shape, BedShape::Rect) { print_models::plate(&p.plate_model) } else { None };
        let plate_model = plate_asset.and_then(|a| Some((print_models::load(&a.mesh).ok()?, print_models::texture(&a.texture)?)));
        // the plate model as wide as the printer's own plate (or a little wider than the bed)
        let plate_fit = plate_model.as_ref().and_then(|(m, tex)| {
            let [pw, ph] = m.plate_size()?;
            let target = printer_model.as_ref().and_then(|pm| pm.plate_size()).map(|s| s[0]).unwrap_or(bx + 4.0);
            let k = target / pw.max(1.0);
            let rect = [bx / 2.0 - pw * k / 2.0, by / 2.0 - ph * k / 2.0, pw * k, ph * k];
            Some((m.clone(), tex.clone(), k, rect))
        });
        // plate top
        let quad = match &plate_fit {
            Some((_, _, _, r)) => [[r[0], r[1]], [r[0] + r[2], r[1]], [r[0] + r[2], r[1] + r[3]], [r[0], r[1] + r[3]]],
            None => [[0.0, 0.0], [bx, 0.0], [bx, by], [0.0, by]],
        };
        if let Some((m, tex, _, r)) = &plate_fit {
            sc.plate_tex = Some((tex.clone(), [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32]));
            sc.plate_finish = m.top_finish();
        }
        for &k in &[0usize, 1, 2, 0, 2, 3] {
            let q = quad[k];
            let ww = w(DVec3::new(q[0], q[1], 0.0));
            sc.bed.extend_from_slice(&[ww[0], ww[1], ww[2], q[0] as f32, q[1] as f32]);
        }
        // the plate's slab under it and a dark frame (printer bed carrier)
        let mut tri = |a: DVec3, b: DVec3, c: DVec3, col: [f32; 3]| {
            let n = (b - a).cross(c - a).normalize_or_zero();
            let nw = smesh::printer_to_world(n);
            for v in [a, b, c] {
                let p = w(v);
                sc.solid.extend_from_slice(&[p[0], p[1], p[2], nw.x as f32, nw.y as f32, nw.z as f32, col[0], col[1], col[2]]);
            }
        };
        let slab = |tri: &mut dyn FnMut(DVec3, DVec3, DVec3, [f32; 3]), x0: f64, y0: f64, x1: f64, y1: f64, z0: f64, z1: f64, col: [f32; 3]| {
            let c = |x: f64, y: f64, z: f64| DVec3::new(x, y, z);
            let faces = [
                [c(x0, y0, z0), c(x1, y0, z0), c(x1, y0, z1), c(x0, y0, z1)],
                [c(x1, y0, z0), c(x1, y1, z0), c(x1, y1, z1), c(x1, y0, z1)],
                [c(x1, y1, z0), c(x0, y1, z0), c(x0, y1, z1), c(x1, y1, z1)],
                [c(x0, y1, z0), c(x0, y0, z0), c(x0, y0, z1), c(x0, y1, z1)],
                [c(x0, y1, z0), c(x1, y1, z0), c(x1, y0, z0), c(x0, y0, z0)],
            ];
            for f in faces {
                tri(f[0], f[1], f[2], col);
                tri(f[0], f[2], f[3], col);
            }
        };
        let plate_col = match p.plate {
            Plate::TexturedPei | Plate::SmoothPei => [0.20, 0.20, 0.21],
            Plate::Glass => [0.55, 0.62, 0.64],
            _ => [0.16, 0.16, 0.17],
        };
        let carrier = printer_model.is_none();
        if matches!(p.shape, BedShape::Rect) {
            if plate_fit.is_none() {
                slab(&mut tri, 0.0, 0.0, bx, by, -1.2, -0.01, plate_col);
            }
            if carrier {
                let (z0, z1) = if plate_fit.is_some() { (-8.5, -0.7) } else { (-9.0, -1.2) };
                slab(&mut tri, -6.0, -6.0, bx + 6.0, by + 6.0, z0, z1, [0.13, 0.135, 0.14]);
            }
        } else {
            let r = bx / 2.0;
            let segs = 72;
            for i in 0..segs {
                let a0 = std::f64::consts::TAU * i as f64 / segs as f64;
                let a1 = std::f64::consts::TAU * (i + 1) as f64 / segs as f64;
                for (rr, z0, z1, col) in [(r, -1.2, -0.01, plate_col), (r + 6.0, -9.0, -1.2, [0.13, 0.135, 0.14])] {
                    if !carrier && rr > r {
                        continue;
                    }
                    let p0 = DVec3::new(r + rr * a0.cos(), r + rr * a0.sin(), 0.0);
                    let p1 = DVec3::new(r + rr * a1.cos(), r + rr * a1.sin(), 0.0);
                    let zz = |p: DVec3, z: f64| DVec3::new(p.x, p.y, z);
                    tri(zz(p0, z0), zz(p1, z0), zz(p1, z1), col);
                    tri(zz(p0, z0), zz(p1, z1), zz(p0, z1), col);
                    tri(DVec3::new(r, r, z0), zz(p1, z0), zz(p0, z0), col);
                }
            }
        }
        // the plate model's edge and underside (its top is the textured quad)
        if let Some((m, _, k, _)) = &plate_fit {
            push_model(&mut sc.model, &m.opaque, [bx / 2.0, by / 2.0], *k, true);
        }
        if let Some(m) = &printer_model {
            push_model(&mut sc.model, &m.opaque, [bx / 2.0, by / 2.0], 1.0, false);
            push_model(&mut sc.glass, &m.glass, [bx / 2.0, by / 2.0], 1.0, false);
        }
        let part_from = sc.solid.len() / 9;
        // the part: always when preparing, see-through on request in the preview
        if !preview || self.print.show_ghost {
            if let Some(ci) = &self.print.calib_item {
                let col = rgbf(s.filament.color);
                for (m, t) in ci.placement.transforms(&ci.mesh, (bx, by)) {
                    let nm = m.inverse().transpose();
                    for tr in ci.shade.iter() {
                        for (pos, n) in tr {
                            let pp = w(m * *pos + t);
                            let nn = smesh::printer_to_world((nm * *n).normalize_or_zero());
                            sc.solid.extend_from_slice(&[pp[0], pp[1], pp[2], nn.x as f32, nn.y as f32, nn.z as f32, col[0], col[1], col[2]]);
                        }
                    }
                }
            } else if let Some(part) = &self.print.part {
                let ts = self.print.placement.transforms(&part.mesh, (bx, by));
                let inside = self.placed_mesh().map(|m| {
                    let (lo, hi) = m.bbox();
                    hi.z <= p.height + 1e-6 && [[lo.x, lo.y], [hi.x, lo.y], [hi.x, hi.y], [lo.x, hi.y]].iter().all(|c| p.on_bed(c[0], c[1]))
                });
                let col = if inside == Some(false) { [0.92, 0.25, 0.2] } else { rgbf(s.filament.color) };
                for (m, t) in ts {
                    let nm = m.inverse().transpose();
                    for tr in part.shade.iter() {
                        for (pos, n) in tr {
                            let pp = w(m * *pos + t);
                            let nn = smesh::printer_to_world((nm * *n).normalize_or_zero());
                            sc.solid.extend_from_slice(&[pp[0], pp[1], pp[2], nn.x as f32, nn.y as f32, nn.z as f32, col[0], col[1], col[2]]);
                        }
                    }
                }
                for it in &self.print.plate {
                    for (m, t) in it.placement.transforms(&it.mesh, (bx, by)) {
                        let nm = m.inverse().transpose();
                        for tr in it.shade.iter() {
                            for (pos, n) in tr {
                                let pp = w(m * *pos + t);
                                let nn = smesh::printer_to_world((nm * *n).normalize_or_zero());
                                sc.solid.extend_from_slice(&[pp[0], pp[1], pp[2], nn.x as f32, nn.y as f32, nn.z as f32, col[0], col[1], col[2]]);
                            }
                        }
                    }
                }
            }
        }
        if preview {
            if let Some(r) = &self.print.ready {
                // the bead buffers are big: shared, not copied
                sc.beads = r.beads.clone();
            }
        }
        let sc = Arc::new(sc);
        self.print.scene = Some((key, sc.clone(), part_from));
        (sc, part_from)
    }

    fn print_colors(&mut self) -> Arc<Colors> {
        let ready_id = self.print.ready.as_ref().map(|r| Arc::as_ptr(r) as usize).unwrap_or(0);
        let mut hidden: Vec<String> = self.print.hidden.iter().map(|r| format!("{:?}", r)).collect();
        hidden.sort();
        let key = hash_of(&[&format!("{}{:?}{:?}", ready_id, self.print.mode, self.print.settings.filament.color), &hidden.join(",")]);
        if let Some((k, c)) = &self.print.colors {
            if *k == key {
                return c.clone();
            }
        }
        let gen = self.print.next_gen();
        let c = match &self.print.ready {
            Some(r) => build_colors(r, self.print.mode, &self.print.hidden, self.print.settings.filament.color, gen),
            None => Colors { gen, bead: vec![], travel: vec![] },
        };
        let c = Arc::new(c);
        self.print.colors = Some((key, c.clone()));
        c
    }

    /// Visible ranges (indices, travel vertices) of the layer and move sliders.
    fn print_ranges(&self) -> ((u32, u32), (u32, u32), Option<[f32; 3]>) {
        let Some(r) = &self.print.ready else { return ((0, 0), (0, 0), None) };
        let out = &r.sliced.out;
        let nl = out.layer_start.len().saturating_sub(1);
        if nl == 0 {
            return ((0, 0), (0, 0), None);
        }
        let hi = self.print.layer_hi.min(nl - 1);
        let lo = self.print.layer_lo.min(hi);
        let start = out.layer_start[lo];
        let top_from = out.layer_start[hi];
        let top_to = out.layer_start[hi + 1];
        let end = if self.print.cut == usize::MAX { top_to } else { (top_from + self.print.cut).min(top_to) };
        let b = &r.beads;
        let (s, e) = (b.idx_before[start], b.idx_before[end]);
        let (ts, te) = (b.travel_before[start], b.travel_before[end]);
        let tool = end.checked_sub(1).and_then(|k| out.moves.get(k)).map(|m| m.b);
        ((s, e - s), (ts, te - ts), tool)
    }

    pub fn print_viewport(&mut self, ui: &mut egui::Ui) {
        if self.print.web_open {
            self.print_web_viewport(ui);
            return;
        }
        self.print.web_rect = None;
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        super::ui::no_hand(ui.ctx(), resp.id);
        self.viewport_size = (rect.width().max(1.0), rect.height().max(1.0));
        let size = self.viewport_size;
        self.print_sync_part();
        self.print_tips_card(ui, rect);
        let (bx, by) = self.print.settings.printer.bed_size();
        let bh = self.print.settings.printer.height;
        let mut bb = crate::kernel::math::BBox::default();
        bb.add(V3::new(-10.0, -10.0, 10.0));
        bb.add(V3::new(bx + 10.0, bh * 0.5, -by - 10.0));
        if self.print.in_printer {
            let p = &self.print.settings.printer;
            if let Some((lo, hi)) = print_models::printer_model(&p.vendor, &p.model).and_then(|f| print_models::load(&f).ok()).and_then(|m| m.bbox()) {
                bb.add(V3::new(lo[0] + bx / 2.0, lo[2], -(lo[1] + by / 2.0)));
                bb.add(V3::new(hi[0] + bx / 2.0, hi[2], -(hi[1] + by / 2.0)));
            }
            if let Some(st) = self.print_fil_stage() {
                for c in st.extent() {
                    bb.add(V3::new(c.x as f64, c.y as f64, c.z as f64));
                }
            }
        }
        if self.fit_pending {
            self.camera.fit(&bb, size.0 / size.1);
            self.fit_pending = false;
        }
        self.camera.depth = bb.diagonal() * 10.0 + 1000.0;
        // ---- navigation, as in the model window ----
        let (mods, pointer) = ui.input(|i| (i.modifiers, i.pointer.clone()));
        let hover = resp.hover_pos();
        let local = |p: Pos2| (p.x - rect.min.x, p.y - rect.min.y);
        let over_slider = hover.is_some_and(|h| h.x > rect.right() - 90.0 || h.y > rect.bottom() - 70.0) && self.print.preview;
        navinput::read(ui, &resp, navinput::View::Space { left: false }, !over_slider).apply(&mut self.camera, rect);
        // ---- the part: pick, drag over the bed, lay flat on a face ----
        let preview = self.print.preview && self.print.ready.is_some();
        let busy = self.print.busy();
        let hit = if !preview && !busy {
            hover.and_then(|hp| {
                let (o, d) = self.camera.ray(local(hp), size);
                let (o, d) = (smesh::world_to_printer(o), smesh::world_to_printer(d));
                let m = self.placed_mesh()?;
                m.raycast(o, d).map(|(ti, t)| (m.normal(ti), o + d * t))
            })
        } else {
            None
        };
        self.print.hover_part = hit.is_some();
        let bed_point = |cam: &Camera, hp: Pos2| -> Option<DVec3> {
            let (o, d) = cam.ray(local(hp), size);
            let (o, d) = (smesh::world_to_printer(o), smesh::world_to_printer(d));
            (d.z.abs() > 1e-9).then(|| o + d * (-o.z / d.z))
        };
        // marks belong to the placement they were painted at
        if !self.print.settings.process.paint.is_empty() && self.print.paint_place != self.print_place_key() {
            self.print.settings.process.paint.clear();
            self.say("3D-Druck: Teil bewegt – die Bemalung wurde entfernt.", MsgKind::Info);
        }
        if let (Some(kind), false) = (self.print.paint_tool, preview || busy) {
            if pointer.primary_down() && resp.hovered() {
                if let Some((_, at)) = hit {
                    let r = self.print.paint_radius;
                    let near = self.print.settings.process.paint.last().is_some_and(|m| m.kind == kind && (DVec3::from_array(m.at) - at).length() < r * 0.6);
                    if !near {
                        self.print.settings.process.paint.push(PaintMark { kind, at: at.to_array(), r });
                        self.print.paint_place = self.print_place_key();
                        if kind == PaintKind::Support && !self.print.settings.process.support {
                            // painted support needs the support settings, not the automatic ones
                            self.print.settings.process.support_build_plate_only = false;
                        }
                    }
                }
            }
        } else if self.print.lay_flat_pick {
            if resp.clicked() {
                if let Some((n, _)) = hit {
                    let un = DMat3::from_rotation_z(-self.print.placement.turn.to_radians()) * n;
                    self.print.placement.rotate_by(smesh::lay_flat_rotation(un));
                    self.print.lay_flat_pick = false;
                    self.say("3D-Druck: das Teil liegt jetzt auf der gewählten Fläche.", MsgKind::Info);
                }
            }
        } else if !preview && !busy {
            if resp.drag_started_by(egui::PointerButton::Primary) && !mods.alt {
                if let (Some(_), Some(hp)) = (hit, hover) {
                    if let Some(bp) = bed_point(&self.camera, hp) {
                        let c = self.print.placement.center.unwrap_or([bx / 2.0, by / 2.0]);
                        self.print.drag = Some([c[0] - bp.x, c[1] - bp.y]);
                    }
                }
            }
            if let (Some(off), Some(hp)) = (self.print.drag, pointer.interact_pos()) {
                if pointer.primary_down() {
                    if let Some(bp) = bed_point(&self.camera, hp) {
                        let c = [(bp.x + off[0]).clamp(0.0, bx), (bp.y + off[1]).clamp(0.0, by)];
                        self.print.placement.center = Some(c);
                    }
                } else {
                    self.print.drag = None;
                }
            }
        }
        // ---- keys: layers and moves ----
        if preview && hover.is_some() {
            let nl = self.print.ready.as_ref().map(|r| r.sliced.plan.layers.len()).unwrap_or(1);
            let (up, down, left, right) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight)));
            let hi = self.print.layer_hi.min(nl - 1);
            if up {
                self.print.layer_hi = (hi + 1).min(nl - 1);
                self.print.cut = usize::MAX;
            }
            if down {
                self.print.layer_hi = hi.saturating_sub(1).max(self.print.layer_lo);
                self.print.cut = usize::MAX;
            }
            if left || right {
                let n = self.print_top_moves();
                let c = self.print.cut.min(n);
                self.print.cut = if left { c.saturating_sub(1) } else { (c + 1).min(n) };
            }
        }
        // ---- GL ----
        let (scene, part_from) = self.print_scene();
        let colors = self.print_colors();
        let (beads, travel, tool) = if preview { self.print_ranges() } else { ((0, 0), (0, 0), None) };
        let mut lines = vec![];
        let p = &self.print.settings.printer.clone();
        let lc = [0.45, 0.48, 0.52, 0.55];
        let outline = p.bed_outline();
        for i in 0..outline.len() {
            let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
            push_line(&mut lines, w(DVec3::new(a[0], a[1], bh)), w(DVec3::new(b[0], b[1], bh)), lc);
        }
        if matches!(p.shape, BedShape::Rect) {
            for c in &outline {
                push_line(&mut lines, w(DVec3::new(c[0], c[1], 0.0)), w(DVec3::new(c[0], c[1], bh)), lc);
            }
        }
        // the nozzle in the printer model: the installed one, or the swap with its own camera
        let now = ui.input(|i| i.time);
        // the spool swap flies its own camera too
        let fil_cam = if self.renderer.is_some() { self.print_fil_camera(now, size.0 / size.1) } else { None };
        let (cam_view, cam_proj) = fil_cam.unwrap_or((self.camera.view(), self.camera.proj(size.0 / size.1)));
        let nozzle = if self.renderer.is_some() { self.print_nozzle_view(now, size.0 / size.1, cam_view, cam_proj) } else { None };
        let (gl_view, gl_proj) = nozzle.as_ref().map(|n| (n.0, n.1)).unwrap_or((cam_view, cam_proj));
        let fil = if self.renderer.is_some() { self.print_fil_frame(gl_view, gl_proj) } else { None };
        let frame = GlFrame {
            mvp: gl_proj * gl_view,
            view: gl_view,
            scene,
            colors,
            plate: plate_index(p.plate),
            bed: [bx as f32, by as f32],
            round: matches!(p.shape, BedShape::Round),
            part_alpha: if preview { 0.22 } else { 1.0 },
            part_from,
            beads,
            travel: if self.print.show_travel { travel } else { (0, 0) },
            lines,
        };
        let painter = ui.painter_at(rect);
        super::ui::graphics_background_bg(&painter, rect, self.creo.bg);
        if self.renderer.is_some() {
            let gpu = self.print.gpu.clone();
            let frame = Arc::new(frame);
            let cb = eframe::egui_glow::CallbackFn::new(move |_info, pp| {
                if let Ok(mut g) = gpu.lock() {
                    let r = g.get_or_insert_with(|| PlateRenderer::new(pp.gl()));
                    r.paint(pp.gl(), &frame);
                }
            });
            painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
        }
        let mut busy = false;
        if let Some((_, _, nf, anim)) = nozzle {
            self.print_nozzle_paint(ui, &painter, rect, nf, anim);
            busy |= anim;
        }
        if let Some((ff, anim)) = fil {
            self.print_fil_paint(ui, &painter, rect, ff, anim);
            busy |= anim;
        }
        if busy {
            // the swap has the viewport to itself: no sliders, no labels of the camera
            return;
        }
        // ---- overlays ----
        let cam = self.camera;
        let to_screen = |p: [f32; 3]| cam.project(V3::new(p[0] as f64, p[1] as f64, p[2] as f64), size).map(|s| pos2(rect.min.x + s.0, rect.min.y + s.1));
        // bed name on the front edge
        if let Some(sp) = to_screen(w(DVec3::new(bx / 2.0, -4.0, 0.0))) {
            painter.text(sp + vec2(0.0, 6.0), Align2::CENTER_TOP, format!("{} · {}", p.name(), print_models::plate(&p.plate_model).map(|a| a.name.as_str()).unwrap_or(p.plate.name())), FontId::proportional(12.0), Color32::from_rgb(70, 76, 84));
        }
        if let Some(t) = tool {
            if let Some(sp) = to_screen(wf(t)) {
                // the nozzle above the last move
                let pts = vec![sp, sp + vec2(-7.0, -14.0), sp + vec2(7.0, -14.0)];
                painter.add(egui::Shape::convex_polygon(pts, Color32::from_rgb(214, 160, 50), Stroke::new(1.0_f32, Color32::from_rgb(110, 76, 20))));
                painter.rect_filled(Rect::from_min_size(sp + vec2(-9.0, -26.0), vec2(18.0, 12.0)), 2.0, Color32::from_rgb(90, 96, 104));
            }
        }
        if !preview {
            for m in &self.print.settings.process.paint {
                let c = DVec3::from_array(m.at);
                if let (Some(a), Some(b)) = (to_screen(w(c)), to_screen(w(c + DVec3::new(m.r, 0.0, 0.0)))) {
                    let col = match m.kind {
                        PaintKind::Support => Color32::from_rgba_unmultiplied(30, 140, 60, 120),
                        PaintKind::Block => Color32::from_rgba_unmultiplied(200, 40, 30, 120),
                        PaintKind::Seam => Color32::from_rgba_unmultiplied(30, 100, 210, 150),
                    };
                    painter.circle_filled(a, a.distance(b).max(2.0), col);
                }
            }
        }
        if let (Some(kind), false) = (self.print.paint_tool, preview) {
            painter.text(rect.center_top() + vec2(0.0, 14.0), Align2::CENTER_TOP, format!("{}: mit gedrückter Maustaste über das Teil malen · Drehen mit Alt + Ziehen", kind.name()), FontId::proportional(14.0), Color32::from_rgb(20, 90, 170));
            if self.print.hover_part {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        } else if self.print.lay_flat_pick {
            painter.text(rect.center_top() + vec2(0.0, 14.0), Align2::CENTER_TOP, "Fläche anklicken, die auf dem Druckbett liegen soll", FontId::proportional(14.0), Color32::from_rgb(20, 90, 170));
            if self.print.hover_part {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        } else if self.print.hover_part && !preview {
            ui.ctx().set_cursor_icon(if self.print.drag.is_some() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
        if !preview {
            self.print_part_info(&painter, rect);
        }
        if preview {
            self.print_sliders(ui, rect);
            self.print_legend(ui, &painter, rect);
        }
        if let Some(j) = &self.print.job {
            let k = j.prog.done.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1000.0;
            let stage = j.prog.stage.lock().map(|s| s.clone()).unwrap_or_default();
            let r = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 40.0), vec2(360.0, 34.0));
            painter.rect_filled(r, 3.0, Color32::from_rgba_unmultiplied(250, 251, 252, 236));
            painter.rect_stroke(r, 3.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
            let bar = Rect::from_min_size(r.min + vec2(10.0, 22.0), vec2(340.0, 5.0));
            painter.rect_filled(bar, 2.0, Color32::from_rgb(220, 224, 228));
            painter.rect_filled(Rect::from_min_size(bar.min, vec2(340.0 * k, 5.0)), 2.0, super::themes::file_tab());
            painter.text(r.min + vec2(10.0, 4.0), Align2::LEFT_TOP, format!("Slicen … {} ({:.0} %)", stage, k * 100.0), FontId::proportional(12.5), TEXT);
        }
        if !self.print_fresh() && self.print.ready.is_some() && preview {
            painter.text(rect.center_top() + vec2(0.0, 12.0), Align2::CENTER_TOP, "Modell oder Einstellungen geändert – die Vorschau ist veraltet. Bitte neu slicen.", FontId::proportional(13.5), Color32::from_rgb(196, 90, 10));
        }
    }

    fn print_top_moves(&self) -> usize {
        let Some(r) = &self.print.ready else { return 0 };
        let out = &r.sliced.out;
        let nl = out.layer_start.len().saturating_sub(1);
        if nl == 0 {
            return 0;
        }
        let hi = self.print.layer_hi.min(nl - 1);
        out.layer_start[hi + 1] - out.layer_start[hi]
    }

    fn print_part_info(&self, painter: &egui::Painter, rect: Rect) {
        let Some(m) = self.placed_mesh() else { return };
        if m.is_empty() {
            painter.text(rect.center(), Align2::CENTER_CENTER, "Kein Modell zum Drucken – erst ein Teil modellieren oder öffnen.", FontId::proportional(15.0), Color32::from_rgb(90, 96, 104));
            return;
        }
        let (lo, hi) = m.bbox();
        let p = &self.print.settings.printer;
        let s = hi - lo;
        let fits = hi.z <= p.height + 1e-6 && [[lo.x, lo.y], [hi.x, lo.y], [hi.x, hi.y], [lo.x, hi.y]].iter().all(|c| p.on_bed(c[0], c[1]));
        let lines = [
            format!("Größe {:.1} × {:.1} × {:.1} mm", s.x, s.y, s.z),
            format!("Volumen {:.2} cm³", m.volume() / 1000.0),
            if fits { "Passt in den Bauraum".to_string() } else { "Passt NICHT in den Bauraum".to_string() },
        ];
        let r = Rect::from_min_size(rect.min + vec2(12.0, 52.0), vec2(230.0, 66.0));
        painter.rect_filled(r, 3.0, Color32::from_rgba_unmultiplied(250, 251, 252, 225));
        painter.rect_stroke(r, 3.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
        for (i, l) in lines.iter().enumerate() {
            let col = if i == 2 && !fits { Color32::from_rgb(200, 40, 30) } else { TEXT };
            painter.text(r.min + vec2(10.0, 8.0 + i as f32 * 18.0), Align2::LEFT_TOP, l, FontId::proportional(12.5), col);
        }
    }

    fn print_sliders(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(r) = self.print.ready.clone() else { return };
        let plan = &r.sliced.plan;
        let nl = plan.layers.len();
        if nl == 0 {
            return;
        }
        if self.print.layer_hi >= nl {
            self.print.layer_hi = nl - 1;
        }
        self.print.layer_lo = self.print.layer_lo.min(self.print.layer_hi);
        // ---- layer slider (right) ----
        let x = rect.right() - 40.0;
        let (y0, y1) = (rect.top() + 70.0, rect.bottom() - 80.0);
        let track = Rect::from_min_max(pos2(x - 3.0, y0), pos2(x + 3.0, y1));
        let p = ui.painter_at(rect);
        let ly = |l: usize| y1 - (y1 - y0) * if nl > 1 { l as f32 / (nl - 1) as f32 } else { 1.0 };
        p.rect_filled(track, 3.0, Color32::from_rgb(214, 218, 222));
        p.rect_filled(Rect::from_min_max(pos2(x - 3.0, ly(self.print.layer_hi)), pos2(x + 3.0, ly(self.print.layer_lo))), 3.0, super::themes::accent());
        // pauses and filament changes beside the track
        for e in &self.print.settings.events {
            if e.layer < nl {
                let y = ly(e.layer);
                let m = Rect::from_min_max(pos2(x + 6.0, y - 3.0), pos2(x + 18.0, y + 3.0));
                p.rect_filled(m, 1.5, event_color(e));
                p.rect_stroke(m, 1.5, Stroke::new(1.0_f32, Color32::from_rgb(60, 64, 70)), StrokeKind::Inside);
            }
        }
        let id = ui.id().with("pr_layer_slider");
        let area = Rect::from_min_max(pos2(x - 40.0, y0 - 14.0), pos2(x + 20.0, y1 + 14.0));
        let sr = ui.interact(area, id, Sense::click_and_drag());
        let busy = self.print.busy();
        let (hi_now, lo_now) = (self.print.layer_hi.min(nl - 1), self.print.layer_lo.min(self.print.layer_hi.min(nl - 1)));
        sr.context_menu(|ui| {
            ui.set_min_width(260.0);
            if hi_now == 0 {
                ui.label("Vor der ersten Schicht geht keine Pause.");
            } else {
                ui.add_enabled_ui(!busy, |ui| {
                    for kind in [EventKind::FilamentChange, EventKind::Pause] {
                        let what = if kind == EventKind::Pause { "Pause" } else { "Filamentwechsel" };
                        if ui.button(format!("{} vor Schicht {}", what, hi_now + 1)).clicked() {
                            self.print_add_events(kind, &[hi_now]);
                            ui.close_menu();
                        }
                        if lo_now != hi_now && lo_now > 0 && ui.button(format!("{} vor Schicht {} und {}", what, lo_now + 1, hi_now + 1)).clicked() {
                            self.print_add_events(kind, &[lo_now, hi_now]);
                            ui.close_menu();
                        }
                    }
                    let here: Vec<usize> = self.print.settings.events.iter().enumerate().filter(|(_, e)| e.layer == hi_now).map(|(i, _)| i).collect();
                    if !here.is_empty() && ui.button(format!("Ereignisse vor Schicht {} entfernen", hi_now + 1)).clicked() {
                        self.print.settings.events.retain(|e| e.layer != hi_now);
                        self.print_events_changed();
                        ui.close_menu();
                    }
                });
            }
            ui.separator();
            if ui.button("Pausen & Filamentwechsel verwalten …").clicked() {
                self.print.panel_tab = EVENTS_TAB;
                if self.print.ev_layers.trim().is_empty() && hi_now > 0 {
                    self.print.ev_layers = (hi_now + 1).to_string();
                }
                ui.close_menu();
            }
        });
        let pick_layer = |py: f32| (((y1 - py) / (y1 - y0)).clamp(0.0, 1.0) * (nl - 1) as f32).round() as usize;
        if sr.drag_started() || sr.clicked() {
            if let Some(pp) = sr.interact_pointer_pos() {
                let dh = (pp.y - ly(self.print.layer_hi)).abs();
                let dl = (pp.y - ly(self.print.layer_lo)).abs();
                self.print.slider_drag = if dl < dh && self.print.layer_lo != self.print.layer_hi { 1 } else { 2 };
            }
        }
        if sr.dragged() || sr.clicked() {
            if let Some(pp) = sr.interact_pointer_pos() {
                let l = pick_layer(pp.y);
                if self.print.slider_drag == 1 {
                    self.print.layer_lo = l.min(self.print.layer_hi);
                } else {
                    self.print.layer_hi = l.max(self.print.layer_lo);
                    self.print.cut = usize::MAX;
                }
            }
        }
        if sr.drag_stopped() {
            self.print.slider_drag = 0;
        }
        if sr.hovered() {
            let s = ui.input(|i| i.raw_scroll_delta.y);
            if s != 0.0 {
                let hi = self.print.layer_hi as i64 + if s > 0.0 { 1 } else { -1 };
                self.print.layer_hi = (hi.clamp(self.print.layer_lo as i64, nl as i64 - 1)) as usize;
                self.print.cut = usize::MAX;
            }
        }
        for (l, top) in [(self.print.layer_hi, true), (self.print.layer_lo, false)] {
            let y = ly(l);
            let c = pos2(x, y);
            p.circle(c, 7.0, Color32::WHITE, Stroke::new(2.0_f32, super::themes::accent()));
            let z = plan.layers[l].z;
            let label = format!("{}\n{:.2}", l + 1, z);
            let g = p.layout(label, FontId::proportional(11.5), TEXT, 60.0);
            let br = Rect::from_min_size(pos2(x - 14.0 - g.size().x - 8.0, y - g.size().y / 2.0 - 3.0), g.size() + vec2(8.0, 6.0));
            if top || self.print.layer_lo != self.print.layer_hi {
                p.rect_filled(br, 2.0, Color32::from_rgba_unmultiplied(255, 255, 255, 235));
                p.rect_stroke(br, 2.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
                p.galley(br.min + vec2(4.0, 3.0), g, TEXT);
            }
        }
        // ---- move slider (bottom), within the top layer ----
        let n = self.print_top_moves();
        if n == 0 {
            return;
        }
        let (x0, x1) = (rect.left() + 60.0, rect.right() - 120.0);
        let y = rect.bottom() - 30.0;
        p.rect_filled(Rect::from_min_max(pos2(x0, y - 3.0), pos2(x1, y + 3.0)), 3.0, Color32::from_rgb(214, 218, 222));
        let cut = self.print.cut.min(n);
        let cx = x0 + (x1 - x0) * cut as f32 / n as f32;
        p.rect_filled(Rect::from_min_max(pos2(x0, y - 3.0), pos2(cx, y + 3.0)), 3.0, super::themes::accent());
        let id = ui.id().with("pr_move_slider");
        let mr = ui.interact(Rect::from_min_max(pos2(x0 - 10.0, y - 14.0), pos2(x1 + 10.0, y + 14.0)), id, Sense::click_and_drag());
        if mr.dragged() || mr.clicked() {
            if let Some(pp) = mr.interact_pointer_pos() {
                let k = (((pp.x - x0) / (x1 - x0)).clamp(0.0, 1.0) * n as f32).round() as usize;
                self.print.cut = if k >= n { usize::MAX } else { k };
            }
        }
        p.circle(pos2(cx, y), 7.0, Color32::WHITE, Stroke::new(2.0_f32, super::themes::accent()));
        // what the slider stands on
        let out = &r.sliced.out;
        let hi = self.print.layer_hi.min(nl - 1);
        let mi = out.layer_start[hi] + cut.saturating_sub(1).min(n - 1);
        if let Some(m) = out.moves.get(mi) {
            let what = match m.kind {
                Kind::Extrude => format!("{} · {:.0} mm/s · {:.2} mm", m.role.name(), m.speed, m.width),
                Kind::Travel => format!("Leerfahrt · {:.0} mm/s", m.speed),
                Kind::Wipe => "Abwischen".to_string(),
                Kind::Retract => "Rückzug".to_string(),
                Kind::Unretract => "Vorschub".to_string(),
            };
            let t = gcode::fmt_time(m.t as f64);
            let label = format!("{}  ·  {}", what, t);
            let g = p.layout_no_wrap(label, FontId::proportional(11.5), TEXT);
            let lx = (cx - g.size().x / 2.0).clamp(rect.left() + 8.0, rect.right() - g.size().x - 8.0);
            p.galley(pos2(lx, y - 12.0 - g.size().y), g, TEXT);
        }
    }

    fn print_legend(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, rect: Rect) {
        let Some(r) = self.print.ready.clone() else { return };
        let st = &r.sliced.out.stats;
        let mode = self.print.mode;
        let x = rect.left() + 12.0;
        let mut y = rect.top() + 52.0;
        let w = 350.0;
        let rows_feature: Vec<Role> = Role::ALL.iter().cloned().filter(|ro| st.role_time.contains_key(ro) || st.role_filament.contains_key(ro)).collect();
        let body_h = match mode {
            ColorMode::Feature | ColorMode::Realistic => rows_feature.len() as f32 * 20.0 + 26.0,
            _ => 70.0,
        };
        let total_h = body_h + 112.0;
        let bg = Rect::from_min_size(pos2(x, y), vec2(w, total_h));
        painter.rect_filled(bg, 3.0, Color32::from_rgba_unmultiplied(250, 251, 252, 232));
        painter.rect_stroke(bg, 3.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
        y += 8.0;
        painter.text(pos2(x + 10.0, y), Align2::LEFT_TOP, mode.name(), FontId::proportional(14.0), TEXT);
        y += 22.0;
        match mode {
            ColorMode::Feature | ColorMode::Realistic => {
                painter.text(pos2(x + w - 80.0, y), Align2::RIGHT_TOP, "Zeit", FontId::proportional(11.5), DIM_TEXT);
                painter.text(pos2(x + w - 10.0, y), Align2::RIGHT_TOP, "Filament", FontId::proportional(11.5), DIM_TEXT);
                y += 16.0;
                for ro in rows_feature {
                    let rr = Rect::from_min_size(pos2(x + 6.0, y - 2.0), vec2(w - 12.0, 20.0));
                    let resp = ui.interact(rr, ui.id().with(("pr_leg", ro)), Sense::click());
                    let hidden = self.print.hidden.contains(&ro);
                    if resp.hovered() {
                        painter.rect_filled(rr, 2.0, HOVER_BG);
                    }
                    if resp.on_hover_text("Anklicken: ein- oder ausblenden").clicked() {
                        if hidden {
                            self.print.hidden.remove(&ro);
                        } else {
                            self.print.hidden.insert(ro);
                        }
                    }
                    let c = if mode == ColorMode::Realistic { self.print.settings.filament.color } else { ro.color() };
                    let sw = Rect::from_min_size(pos2(x + 10.0, y + 2.0), vec2(12.0, 12.0));
                    painter.rect_filled(sw, 2.0, if hidden { Color32::from_rgb(220, 222, 224) } else { Color32::from_rgb(c[0], c[1], c[2]) });
                    painter.rect_stroke(sw, 2.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
                    let tc = if hidden { DIM_TEXT } else { TEXT };
                    painter.text(pos2(x + 30.0, y), Align2::LEFT_TOP, ro.name(), FontId::proportional(12.5), tc);
                    let t = st.role_time.get(&ro).copied().unwrap_or(0.0);
                    let pctv = if st.time > 0.0 { t / st.time * 100.0 } else { 0.0 };
                    painter.text(pos2(x + w - 80.0, y), Align2::RIGHT_TOP, format!("{}  {:.0} %", gcode::fmt_time(t), pctv), FontId::proportional(11.5), tc);
                    let g = st.role_filament.get(&ro).copied().unwrap_or(0.0) * r.settings.filament.area() / 1000.0 * r.settings.filament.density;
                    painter.text(pos2(x + w - 10.0, y), Align2::RIGHT_TOP, format!("{:.2} g", g), FontId::proportional(11.5), tc);
                    y += 20.0;
                }
                y += 6.0;
            }
            _ => {
                let id = Arc::as_ptr(&r) as usize;
                let (lo, hi) = match self.print.range_cache {
                    Some((k, m, v)) if k == id && m == mode => v,
                    _ => {
                        let v = value_range(mode, &r);
                        self.print.range_cache = Some((id, mode, v));
                        v
                    }
                };
                let bar = Rect::from_min_size(pos2(x + 12.0, y + 6.0), vec2(w - 24.0, 14.0));
                let mut mesh = egui::Mesh::default();
                let steps = 24;
                for i in 0..=steps {
                    let t = i as f32 / steps as f32;
                    let c = ramp_u8(t);
                    let col = Color32::from_rgb(c[0], c[1], c[2]);
                    let xx = bar.left() + bar.width() * t;
                    mesh.colored_vertex(pos2(xx, bar.top()), col);
                    mesh.colored_vertex(pos2(xx, bar.bottom()), col);
                    if i > 0 {
                        let k = (i * 2) as u32;
                        mesh.add_triangle(k - 2, k - 1, k);
                        mesh.add_triangle(k - 1, k + 1, k);
                    }
                }
                painter.add(egui::Shape::mesh(mesh));
                let f = |v: f32| if (hi - lo) < 10.0 { format!("{:.2}", v) } else { format!("{:.0}", v) };
                painter.text(pos2(bar.left(), bar.bottom() + 4.0), Align2::LEFT_TOP, format!("{} {}", f(lo), mode.unit()), FontId::proportional(12.0), TEXT);
                painter.text(pos2(bar.right(), bar.bottom() + 4.0), Align2::RIGHT_TOP, format!("{} {}", f(hi), mode.unit()), FontId::proportional(12.0), TEXT);
                y += 60.0;
            }
        }
        painter.line_segment([pos2(x + 8.0, y), pos2(x + w - 8.0, y)], Stroke::new(1.0_f32, SEP));
        y += 6.0;
        for (k, v) in [
            ("Druckzeit", pause_text(st)),
            ("Filament", format!("{:.2} m · {:.2} cm³", st.filament_mm / 1000.0, st.volume_cm3)),
            ("Gewicht · Kosten", format!("{:.1} g · {:.2} €", st.grams, st.cost)),
            ("Schichten", format!("{} · {:.2} mm hoch", st.layers, st.max_z)),
        ] {
            painter.text(pos2(x + 10.0, y), Align2::LEFT_TOP, k, FontId::proportional(12.5), LABEL);
            painter.text(pos2(x + 120.0, y), Align2::LEFT_TOP, v, FontId::proportional(12.5), TEXT);
            y += 18.0;
        }
    }

    // ------------------------------------------------------------------ windows

    pub fn print_windows(&mut self, ctx: &egui::Context) {
        if self.tab != Tab::Print {
            return;
        }
        self.print_printer_dialog(ctx);
        if self.print.stats_open {
            self.print_stats_window(ctx);
        }
        if self.print.net_open {
            self.print_net_window(ctx);
        }
        if self.print.zoff_open {
            self.print_zoff_window(ctx);
        }
        self.print_nozzle_windows(ctx);
    }

    fn print_stats_window(&mut self, ctx: &egui::Context) {
        let Some(r) = self.print.ready.clone() else {
            self.print.stats_open = false;
            return;
        };
        let st = &r.sliced.out.stats;
        let f = &r.settings.filament;
        let open = super::dlgkit::cwin(ctx, "pr_stats", "Druckstatistik", pos2(420.0, 200.0), 460.0, |ui| {
            super::dlgkit::pad(ui, 10.0, |ui| {
                egui::Grid::new("pr_stats_grid").min_row_height(20.0).striped(true).num_columns(4).spacing(vec2(18.0, 6.0)).show(ui, |ui| {
                    for h in ["Linientyp", "Zeit", "Anteil", "Filament"] {
                        ui.label(egui::RichText::new(h).size(12.5).color(DIM_TEXT));
                    }
                    ui.end_row();
                    for ro in Role::ALL {
                        let t = st.role_time.get(&ro).copied().unwrap_or(0.0);
                        let e = st.role_filament.get(&ro).copied().unwrap_or(0.0);
                        if t <= 0.0 && e <= 0.0 {
                            continue;
                        }
                        ui.label(ro.name());
                        ui.label(gcode::fmt_time(t));
                        ui.label(format!("{:.1} %", if st.time > 0.0 { t / st.time * 100.0 } else { 0.0 }));
                        ui.label(format!("{:.2} m · {:.2} g", e / 1000.0, e * f.area() / 1000.0 * f.density));
                        ui.end_row();
                    }
                    ui.label("Leerfahrten");
                    ui.label(gcode::fmt_time(st.travel_time));
                    ui.label(format!("{:.1} %", if st.time > 0.0 { st.travel_time / st.time * 100.0 } else { 0.0 }));
                    ui.label("");
                    ui.end_row();
                });
                super::dlgkit::hline(ui);
                for (k, v) in [
                    ("Druckzeit", pause_text(st)),
                    ("Schichten", st.layers.to_string()),
                    ("Filament", format!("{:.2} m ({:.2} cm³)", st.filament_mm / 1000.0, st.volume_cm3)),
                    ("Gewicht", format!("{:.2} g", st.grams)),
                    ("Kosten", format!("{:.2} € ({:.2} €/kg)", st.cost, f.cost)),
                    ("Drucker", r.settings.printer.name()),
                    ("Filament", format!("{} ({})", f.name, f.material.code())),
                    ("Profil", r.settings.process.name.clone()),
                ] {
                    ui.horizontal(|ui| {
                        ui.add_sized(vec2(110.0, 18.0), egui::Label::new(egui::RichText::new(k).color(LABEL)));
                        ui.label(v);
                    });
                }
            });
        });
        if !open {
            self.print.stats_open = false;
        }
    }

    fn print_printer_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.print.printer_dlg.take() else { return };
        let mut keep = true;
        let mut apply = false;
        let mut save_own = false;
        let all: Vec<Printer> = self.print.user_printers.iter().cloned().chain(printers::all_printers()).collect();
        let open = super::dlgkit::cwin(ctx, "pr_printer_dlg", "Drucker", pos2(300.0, 140.0), 860.0, |ui| {
            super::dlgkit::pad(ui, 10.0, |ui| {
                ui.horizontal_top(|ui| {
                    // list
                    ui.vertical(|ui| {
                        ui.set_width(300.0);
                        super::dlgkit::lbl(ui, "Suchen");
                        super::dlgkit::field(ui, &mut d.filter, 300.0, true);
                        let (lr, _) = super::dlgkit::white_box(ui, 300.0, 430.0, Color32::WHITE);
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(lr.shrink(2.0)).layout(egui::Layout::top_down(egui::Align::Min)));
                        egui::ScrollArea::vertical().id_salt("pr_plist").show(&mut child, |ui| {
                            let q = d.filter.to_lowercase();
                            let mut vendor = None::<String>;
                            for (i, p) in all.iter().enumerate() {
                                let name = p.name();
                                if !q.is_empty() && !name.to_lowercase().contains(&q) {
                                    continue;
                                }
                                if vendor.as_deref() != Some(p.vendor.as_str()) {
                                    vendor = Some(p.vendor.clone());
                                    ui.label(egui::RichText::new(if p.vendor.is_empty() { "Eigene Drucker" } else { &p.vendor }).size(12.0).color(DIM_TEXT));
                                }
                                let sel = d.sel == Some(i) || (d.sel.is_none() && name == d.draft.name());
                                let (rr, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                                if sel {
                                    ui.painter().rect_filled(rr, 0.0, super::dlgkit::ROW_SEL);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(rr, 0.0, HOVER_BG);
                                }
                                ui.painter().text(pos2(rr.left() + 12.0, rr.center().y), Align2::LEFT_CENTER, &p.model, FontId::proportional(13.0), TEXT);
                                ui.painter().text(pos2(rr.right() - 8.0, rr.center().y), Align2::RIGHT_CENTER, format!("{:.0}×{:.0}×{:.0}", p.bed_x, p.bed_y, p.height), FontId::proportional(11.5), DIM_TEXT);
                                if resp.clicked() {
                                    d.sel = Some(i);
                                    d.draft = p.clone();
                                }
                            }
                        });
                        ui.add_space(6.0);
                        if super::dlgkit::btn(ui, "Neuer eigener Drucker", 300.0, 0) {
                            d.draft = printers::custom_printer(220.0, 220.0, 250.0, false);
                            d.sel = None;
                        }
                    });
                    ui.add_space(12.0);
                    // details
                    ui.vertical(|ui| {
                        ui.set_width(520.0);
                        let p = &mut d.draft;
                        ui.horizontal(|ui| {
                            super::dlgkit::lbl(ui, "Hersteller");
                            super::dlgkit::field(ui, &mut p.vendor, 150.0, true);
                            super::dlgkit::lbl(ui, "Modell");
                            super::dlgkit::field(ui, &mut p.model, 220.0, true);
                        });
                        egui::ScrollArea::vertical().id_salt("pr_pdetail").max_height(470.0).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 3.0);
                            section(ui, "Bauraum");
                            let mut round = matches!(p.shape, BedShape::Round);
                            if flag(ui, "Rundes Druckbett (Delta)", &mut round) {
                                p.shape = if round { BedShape::Round } else { BedShape::Rect };
                                p.origin_center = round;
                            }
                            num(ui, if round { "Durchmesser" } else { "Breite X" }, &mut p.bed_x, 10.0, 2000.0, "mm", 1);
                            if !round {
                                num(ui, "Tiefe Y", &mut p.bed_y, 10.0, 2000.0, "mm", 1);
                            } else {
                                p.bed_y = p.bed_x;
                            }
                            num(ui, "Höhe Z", &mut p.height, 10.0, 2000.0, "mm", 1);
                            flag(ui, "Nullpunkt in der Bettmitte", &mut p.origin_center);
                            pick(ui, "pr_dplate", "Druckplatte", &mut p.plate, &Plate::ALL, |x| x.name());
                            section(ui, "Extruder");
                            num(ui, "Düsendurchmesser", &mut p.nozzle, 0.1, 2.0, "mm", 2);
                            num(ui, "Filamentdurchmesser", &mut p.filament_diameter, 1.0, 3.5, "mm", 2);
                            flag(ui, "Direktantrieb", &mut p.direct_drive);
                            num(ui, "Rückzugslänge", &mut p.retract_length, 0.0, 15.0, "mm", 2);
                            num(ui, "Rückzugsgeschwindigkeit", &mut p.retract_speed, 1.0, 200.0, "mm/s", 0);
                            num(ui, "Z-Sprung", &mut p.z_hop, 0.0, 5.0, "mm", 2);
                            section(ui, "Bewegung");
                            pick(ui, "pr_flavor", "Firmware", &mut p.flavor, &Flavor::ALL, |x| x.name());
                            num(ui, "Max. Geschwindigkeit", &mut p.max_speed, 10.0, 2000.0, "mm/s", 0);
                            num(ui, "Max. Beschleunigung", &mut p.max_accel, 100.0, 100000.0, "mm/s²", 0);
                            num(ui, "Eckengeschwindigkeit", &mut p.corner_velocity, 0.5, 50.0, "mm/s", 1);
                            num(ui, "Max. Z-Geschwindigkeit", &mut p.max_z_speed, 1.0, 1000.0, "mm/s", 0);
                            flag(ui, "Maschinengrenzen in den G-Code schreiben", &mut p.emit_limits);
                            print_advanced::caps_section(ui, &mut p.caps);
                            let mut th = p.thumbnail > 0;
                            if flag(ui, "Vorschaubild in den G-Code (300 × 300)", &mut th) {
                                p.thumbnail = if th { 300 } else { 0 };
                            }
                            section(ui, "Start-G-Code");
                            ui.add(egui::TextEdit::multiline(&mut p.start_gcode).code_editor().desired_rows(8).desired_width(500.0));
                            section(ui, "End-G-Code");
                            ui.add(egui::TextEdit::multiline(&mut p.end_gcode).code_editor().desired_rows(6).desired_width(500.0));
                            section(ui, "Pause und Filamentwechsel");
                            ui.label(egui::RichText::new(format!(
                                "Leer = Standard für {}: Pause „{}“, Filamentwechsel „{}“. Der Kopf ist dann schon angehoben und geparkt. Versteht die Firmware den Befehl nicht (Marlin ohne PARK_HEAD_ON_PAUSE kennt kein M601), hier z. B. M0 oder M25 eintragen.",
                                p.flavor.name(),
                                gcode::pause_command(p.flavor),
                                gcode::change_command(p.flavor)
                            )).size(11.5).color(DIM_TEXT));
                            ui.horizontal(|ui| {
                                ui.add_sized(vec2(130.0, 20.0), egui::Label::new("Pause"));
                                ui.add(egui::TextEdit::multiline(&mut p.pause_gcode).code_editor().hint_text(gcode::pause_command(p.flavor)).desired_rows(1).desired_width(360.0));
                            });
                            ui.horizontal(|ui| {
                                ui.add_sized(vec2(130.0, 20.0), egui::Label::new("Filamentwechsel"));
                                ui.add(egui::TextEdit::multiline(&mut p.change_gcode).code_editor().hint_text(gcode::change_command(p.flavor)).desired_rows(1).desired_width(360.0));
                            });
                            section(ui, "G-Code beim Schichtwechsel");
                            ui.add(egui::TextEdit::multiline(&mut p.layer_gcode).code_editor().desired_rows(3).desired_width(500.0));
                            ui.label(egui::RichText::new("Platzhalter wie in Orca: [bed_temperature_initial_layer_single], [nozzle_temperature_initial_layer], {if …}…{endif}, {max_layer_z} …").size(11.5).color(DIM_TEXT));
                        });
                    });
                });
                match super::dlgkit::footer(ui, &[("Als eigenen Drucker speichern", true)], &[("OK", true), ("Abbrechen", true)]) {
                    Some("Als eigenen Drucker speichern") => save_own = true,
                    Some("OK") => apply = true,
                    Some("Abbrechen") => keep = false,
                    _ => {}
                }
            });
        });
        if save_own {
            let mut p = d.draft.clone();
            if p.vendor.is_empty() && p.model.is_empty() {
                p.model = "Eigener Drucker".into();
            }
            self.print.user_printers.retain(|x| x.name() != p.name());
            self.print.user_printers.insert(0, p.clone());
            self.say(format!("Drucker „{}“ gespeichert.", p.name()), MsgKind::Success);
            d.sel = Some(0);
        }
        if apply {
            let errs = Settings { printer: d.draft.clone(), ..self.print.settings.clone() }.validate();
            let p = d.draft.clone();
            let changed_kind = p.nozzle != self.print.settings.printer.nozzle || p.name() != self.print.settings.printer.name();
            if changed_kind {
                self.print_set_printer(p);
            } else {
                self.print.settings.printer = p;
            }
            if !errs.is_empty() && !changed_kind {
                self.say(format!("3D-Druck: {}", errs[0]), MsgKind::Warning);
            }
            keep = false;
        }
        if keep && open {
            self.print.printer_dlg = Some(d);
        }
    }

    // ------------------------------------------------------------------ network printer

    fn print_net_window(&mut self, ctx: &egui::Context) {
        let mut c = self.print.net.clone();
        let busy = self.print.net_job.is_some();
        let mut test = false;
        let mut send = false;
        let fresh = self.print_fresh();
        let bambu = self.print.settings.printer.flavor == Flavor::Bambu;
        let status = self.print.net_status.clone();
        let open = super::dlgkit::cwin(ctx, "pr_net", "Netzwerkdrucker", pos2(460.0, 160.0), 470.0, |ui| {
            super::dlgkit::pad(ui, 10.0, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
                let names: Vec<&str> = HostKind::ALL.iter().map(|k| k.name()).collect();
                let mut k = HostKind::ALL.iter().position(|x| *x == c.kind).unwrap_or(0);
                super::dlgkit::lbl(ui, "Art des Druckers");
                if super::dlgkit::combo(ui, "pr_net_kind", 440.0, &mut k, &names, !busy, Some(Icon::PrPrinter)) {
                    c.kind = HostKind::ALL[k];
                }
                super::dlgkit::lbl(ui, "Adresse (IP oder Name, optional mit :Port)");
                super::dlgkit::field(ui, &mut c.host, 440.0, !busy);
                ui.label(
                    egui::RichText::new(match c.kind {
                        HostKind::Moonraker => "z. B. 192.168.1.50 (Mainsail/Fluidd) oder 192.168.1.50:7125 (Moonraker direkt)",
                        HostKind::OctoPrint => "z. B. octopi.local oder 192.168.1.20/octoprint",
                        HostKind::Duet => "z. B. duet3.local (https://… für Drucker hinter einem TLS-Proxy)",
                        HostKind::Bambu => "IP-Adresse des Druckers, z. B. 192.168.1.40 (LAN-Modus einschalten)",
                    })
                    .size(11.5)
                    .color(DIM_TEXT),
                );
                super::dlgkit::lbl(ui, c.kind.key_label());
                ui.add_enabled(!busy, dlgkit::edit(&mut c.key).password(true).desired_width(440.0));
                if c.kind == HostKind::Bambu {
                    super::dlgkit::lbl(ui, "Seriennummer (Drucker ▸ Einstellungen ▸ Gerät)");
                    super::dlgkit::field(ui, &mut c.serial, 440.0, !busy);
                }
                super::dlgkit::chk(ui, &mut c.start, "Druck nach dem Hochladen sofort starten", !busy);
                if bambu && c.kind != HostKind::Bambu {
                    ui.label(
                        egui::RichText::new("Für Bambu-Drucker oben „Bambu Lab (LAN-Modus)“ wählen: Upload per FTPS, Druckstart per MQTT.")
                            .size(12.0)
                            .color(Color32::from_rgb(200, 120, 0)),
                    );
                }
                super::dlgkit::hline(ui);
                ui.horizontal(|ui| {
                    if super::dlgkit::btn(ui, "Verbindung testen", 150.0, if busy || c.host.trim().is_empty() { 2 } else { 0 }) && !busy {
                        test = true;
                    }
                    let ok = fresh && !busy && (!bambu || c.kind == HostKind::Bambu) && !c.host.trim().is_empty();
                    if super::dlgkit::btn(ui, if c.start { "Senden und drucken" } else { "Nur hochladen" }, 170.0, if ok { 1 } else { 2 }) && ok {
                        send = true;
                    }
                    if busy {
                        ui.spinner();
                    }
                });
                if !fresh {
                    ui.label(egui::RichText::new("Zum Senden zuerst slicen.").size(12.0).color(DIM_TEXT));
                }
                if let Some(st) = &status {
                    let (t, col) = match st {
                        Ok(m) => (m.as_str(), Color32::from_rgb(30, 140, 60)),
                        Err(e) => (e.as_str(), Color32::from_rgb(200, 40, 30)),
                    };
                    ui.label(egui::RichText::new(t).size(12.5).color(col));
                }
                ui.label(egui::RichText::new("Der Schlüssel wird nur lokal in den SolidWork-Einstellungen gespeichert.").size(11.0).color(DIM_TEXT));
            });
        });
        if c != self.print.net {
            self.print.net = c;
            self.print.net_status = None;
        }
        if test {
            self.print_net(NetWhat::Test, network::test);
        }
        if send {
            self.print_send();
        }
        if !open {
            self.print.net_open = false;
        }
    }

    // ------------------------------------------------------------------ Z offset assistant

    fn print_zoff_window(&mut self, ctx: &egui::Context) {
        let s = self.print.settings.clone();
        let ready = self.print.ready.clone().filter(|_| self.print_fresh());
        let a = zoffset::advise(&s, ready.as_ref().map(|r| &r.sliced.plan));
        let flavor = s.printer.flavor;
        let net_ok = !self.print.net.host.trim().is_empty() && flavor != Flavor::Bambu;
        let busy = self.print.net_job.is_some();
        let mut live: Option<String> = None;
        let mut test_save = false;
        let mut test_send = false;
        let offs = zoffset::test_offsets(a.adjust);
        let mut copied: Option<String> = None;
        let open = super::dlgkit::cwin(ctx, "pr_zoff", "Z-Offset-Assistent", pos2(380.0, 120.0), 600.0, |ui| {
            super::dlgkit::pad(ui, 6.0, |ui| {
                let tall = (ui.ctx().screen_rect().height() - 220.0).clamp(300.0, 680.0);
                egui::ScrollArea::vertical().max_height(tall).min_scrolled_height(tall).auto_shrink([false, true]).show(ui, |ui| {
                    ui.set_width(588.0);
                    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                    let w = ui.available_width() - 2.0 * ROW_PAD;
                    // wrapped text in the dialog's column
                    let para = |ui: &mut egui::Ui, t: &str, size: f32, col: Color32| {
                        wrapped(ui, ROW_PAD, w, egui::RichText::new(t).size(size).color(col));
                    };
                    let bullets = |ui: &mut egui::Ui, items: &[String], numbered: bool| {
                        for (i, t) in items.iter().enumerate() {
                            ui.horizontal_top(|ui| {
                                ui.add_space(ROW_PAD);
                                let mark = if numbered { format!("{}.", i + 1) } else { "•".to_string() };
                                ui.add_sized(vec2(18.0, 16.0), egui::Label::new(egui::RichText::new(mark).size(12.5).color(SECTION_TEXT)));
                                wrapped(ui, 0.0, w - 24.0, egui::RichText::new(t).size(12.5).color(TEXT));
                            });
                        }
                    };
                    para(ui, &format!("{} · {} · {}", s.printer.name(), s.filament.name, s.printer.plate.name()), 12.0, Color32::from_rgb(128, 134, 140));
                    // ---- recommendation: one value, then where it comes from ----
                    draw_section(ui, "Empfehlung");
                    {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::hover());
                        let card = Rect::from_min_max(pos2(r.left() + ROW_PAD, r.top()), pos2(r.right() - ROW_PAD, r.bottom()));
                        let p = ui.painter();
                        p.rect_filled(card, 6.0, Color32::WHITE);
                        p.rect_stroke(card, 6.0, Stroke::new(1.0_f32, Color32::from_rgb(214, 219, 224)), StrokeKind::Inside);
                        let (big, what) = if a.adjust.abs() < 1e-9 {
                            ("±0,00 mm".to_string(), "Offset wie für PLA lassen".to_string())
                        } else {
                            (format!("{} mm", de_mm(a.adjust)), if a.adjust < 0.0 { "Düse näher ans Bett" } else { "Düse weiter vom Bett weg" }.to_string())
                        };
                        p.text(pos2(card.left() + 14.0, card.center().y), Align2::LEFT_CENTER, &big, FontId::proportional(22.0), super::themes::accent());
                        let bw = p.layout_no_wrap(big.clone(), FontId::proportional(22.0), super::themes::accent()).size().x;
                        p.text(pos2(card.left() + 28.0 + bw, card.center().y - 8.0), Align2::LEFT_CENTER, &what, FontId::proportional(13.0), TEXT);
                        p.text(pos2(card.left() + 28.0 + bw, card.center().y + 9.0), Align2::LEFT_CENTER, "gegenüber dem für PLA eingestellten Offset", FontId::proportional(11.5), Color32::from_rgb(128, 134, 140));
                    }
                    ui.add_space(4.0);
                    for (why, d) in &a.reasons {
                        ui.horizontal_top(|ui| {
                            ui.add_space(ROW_PAD);
                            let chip = if d.abs() > 1e-9 { de_mm(*d) } else { "±0,00".into() };
                            let (cr, _) = ui.allocate_exact_size(vec2(52.0, 18.0), Sense::hover());
                            ui.painter().rect_filled(cr, 9.0, Color32::from_rgb(234, 237, 240));
                            ui.painter().text(cr.center(), Align2::CENTER_CENTER, chip, FontId::proportional(11.5), LABEL);
                            wrapped(ui, 0.0, w - 60.0, egui::RichText::new(why).size(12.5).color(TEXT));
                        });
                    }
                    let good = (1.9..=2.7).contains(&a.squish);
                    row(ui, "Anpressung der ersten Schicht (Breite ÷ Höhe)", 180.0, |ui| {
                        ui.label(egui::RichText::new(format!("{} : 1 {}", de_num(a.squish, 1), if good { "· gut" } else { "· gut sind 2–2,5" })).size(13.0).color(if good { Color32::from_rgb(30, 140, 60) } else { Color32::from_rgb(200, 110, 0) }));
                        false
                    });
                    // ---- live adjustment ----
                    if flavor != Flavor::Bambu {
                        draw_section(ui, "Während der ersten Schicht nachstellen");
                        para(ui, "Negativ = Düse näher ans Bett, positiv = weiter weg.", 12.0, Color32::from_rgb(128, 134, 140));
                        let mut hovered = None;
                        ui.horizontal(|ui| {
                            ui.add_space(ROW_PAD);
                            let (area, _) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
                            let p = ui.painter().clone();
                            p.rect_filled(area, 6.0, Color32::from_rgb(234, 237, 240));
                            let steps = [-0.05, -0.02, -0.01, 0.01, 0.02, 0.05];
                            let cw = area.width() / steps.len() as f32;
                            for (k, d) in steps.iter().enumerate() {
                                let cell = Rect::from_min_size(pos2(area.left() + k as f32 * cw, area.top()), vec2(cw, area.height())).shrink(3.0);
                                let resp = ui.interact(cell, ui.id().with(("pr_zoff_step", k)), if busy { Sense::hover() } else { Sense::click() });
                                let cmd = zoffset::live_command(flavor, *d);
                                if resp.hovered() {
                                    hovered = Some(cmd.clone());
                                    p.rect_filled(cell, 5.0, Color32::WHITE);
                                    p.rect_stroke(cell, 5.0, Stroke::new(1.0_f32, Color32::from_rgb(208, 213, 218)), StrokeKind::Inside);
                                }
                                let col = if *d < 0.0 { Color32::from_rgb(40, 100, 200) } else { Color32::from_rgb(200, 110, 0) };
                                p.text(cell.center(), Align2::CENTER_CENTER, de_mm(*d), FontId::proportional(13.5), col);
                                let tip = if net_ok { format!("An den Drucker senden: {}", cmd) } else { format!("Befehl kopieren: {}", cmd) };
                                if resp.on_hover_text(tip).clicked() {
                                    if net_ok {
                                        live = Some(cmd);
                                    } else {
                                        ui.ctx().copy_text(cmd.clone());
                                        copied = Some(cmd);
                                    }
                                }
                            }
                        });
                        let shown = hovered.unwrap_or_else(|| zoffset::live_command(flavor, -0.02));
                        ui.horizontal(|ui| {
                            ui.add_space(ROW_PAD);
                            ui.label(egui::RichText::new("Befehl").size(12.0).color(Color32::from_rgb(128, 134, 140)));
                            ui.label(egui::RichText::new(shown).monospace().size(12.0).color(TEXT));
                        });
                        para(
                            ui,
                            if net_ok { "Ein Klick sendet den Befehl sofort an den Drucker." } else { "Ein Klick kopiert den Befehl (für die Konsole des Druckers). Mit eingetragenem Netzwerkdrucker wird er direkt gesendet." },
                            11.5,
                            Color32::from_rgb(128, 134, 140),
                        );
                    }
                    // ---- symptoms: two wrapped columns, the fix with a coloured dot ----
                    draw_section(ui, "Woran man die erste Schicht erkennt");
                    {
                        let left_w = (w * 0.52).floor();
                        let right_w = w - left_w - 22.0;
                        for (i, (sym, fix, dir)) in zoffset::SYMPTOMS.iter().enumerate() {
                            let col = match dir {
                                0 => Color32::from_rgb(30, 140, 60),
                                -1 => Color32::from_rgb(40, 100, 200),
                                _ => Color32::from_rgb(200, 110, 0),
                            };
                            let p = ui.painter().clone();
                            let gl = p.layout(sym.to_string(), FontId::proportional(12.5), TEXT, left_w - 8.0);
                            let gr = p.layout(fix.to_string(), FontId::proportional(12.5), col, right_w);
                            let h = gl.size().y.max(gr.size().y) + 10.0;
                            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                            let r = Rect::from_min_max(pos2(r.left() + ROW_PAD, r.top()), pos2(r.right() - ROW_PAD, r.bottom()));
                            if i % 2 == 0 {
                                p.rect_filled(r, 3.0, Color32::from_rgb(244, 246, 248));
                            }
                            p.galley(pos2(r.left() + 6.0, r.top() + 5.0), gl, TEXT);
                            p.circle_filled(pos2(r.left() + left_w + 8.0, r.top() + 5.0 + 8.0), 4.0, col);
                            p.galley(pos2(r.left() + left_w + 18.0, r.top() + 5.0), gr, col);
                        }
                    }
                    // ---- test print ----
                    draw_section(ui, "Testdruck");
                    para(
                        ui,
                        &format!(
                            "{} Felder in einer Reihe, von links nach rechts {} mm (das linke hat vorne eine Lasche). Das glatteste Feld wählen und dessen Wert übernehmen.",
                            offs.len(),
                            offs.iter().map(|d| de_mm(*d)).collect::<Vec<_>>().join(" / ")
                        ),
                        12.5,
                        TEXT,
                    );
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(ROW_PAD);
                        if super::dlgkit::btn(ui, "Testdruck speichern …", 170.0, 0) {
                            test_save = true;
                        }
                        let k = if net_ok && !busy { 1 } else { 2 };
                        let hit = super::dlgkit::btn(ui, "An Drucker senden", 170.0, k);
                        if hit && k == 1 {
                            test_send = true;
                        }
                    });
                    if !net_ok {
                        para(ui, "Zum Senden unter „Netzwerkdrucker“ die Adresse des Druckers eintragen.", 11.5, Color32::from_rgb(128, 134, 140));
                    }
                    draw_section(ui, "Grundeinstellung finden");
                    bullets(ui, &a.calibrate, true);
                    draw_section(ui, "Dauerhaft speichern");
                    bullets(ui, &a.save, false);
                    if !a.tips.is_empty() {
                        draw_section(ui, "Hinweise");
                        bullets(ui, &a.tips, false);
                    }
                    ui.add_space(6.0);
                });
            });
        });
        if let Some(cmd) = copied {
            self.say(format!("Z-Offset: Befehl kopiert – {}", cmd), MsgKind::Info);
        }
        if let Some(cmd) = live {
            self.print_net(NetWhat::Gcode, move |c| network::run_gcode(c, &cmd));
        }
        if test_save || test_send {
            let (_, g) = zoffset::test_print(&s, &offs);
            let name = format!("Z-Offset-Test_{}_{}.gcode", s.filament.material.code().replace(' ', ""), s.printer.model.replace(' ', ""));
            if test_save {
                let dir = self.work_dir();
                self.pick(super::creo::PickMode::Save, "Z-Offset-Testdruck speichern", "G-Code (.gcode)", &["gcode"], Some(dir), &name, move |app, path| match std::fs::write(&path, g.as_bytes()) {
                    Ok(()) => app.say(format!("Z-Offset-Testdruck gespeichert: {}", path.display()), MsgKind::Success),
                    Err(e) => app.say(format!("Testdruck konnte nicht gespeichert werden: {}", e), MsgKind::Error),
                });
            } else {
                self.say("Drucker: sende den Z-Offset-Testdruck …", MsgKind::Info);
                self.print_net(NetWhat::Send, move |c| network::send(c, &name, g.as_bytes()));
            }
        }
        if !open {
            self.print.zoff_open = false;
        }
    }
}

/// Wrapped text `w` wide, `indent` from the left: every line starts at the indent (a wrapped
/// label laid out inline would start its second line at the row's left edge).
fn wrapped(ui: &mut egui::Ui, indent: f32, w: f32, text: egui::RichText) {
    ui.horizontal_top(|ui| {
        ui.add_space(indent);
        ui.vertical(|ui| {
            ui.set_width(w);
            ui.add(egui::Label::new(text).wrap());
        });
    });
}

/// A number the German way: decimal comma, real minus sign.
fn de_num(v: f64, dec: usize) -> String {
    format!("{:.*}", dec, v).replace('.', ",").replace('-', "−")
}

/// A signed millimetre step: "−0,02", "+0,05".
fn de_mm(v: f64) -> String {
    format!("{:+.2}", v).replace('.', ",").replace('-', "−")
}

const TAB_NAMES: [&str; 9] = ["Qualität", "Festigkeit", "Geschwindigkeit", "Stützen", "Haftung", "Kühlung", "Weiteres", "Erweitert", "Pause/Wechsel"];
/// index of the "Pause/Wechsel" tab (not part of the settings search)
const EVENTS_TAB: usize = 8;

/// A colour swatch button (same size as the icon boxes) that opens the filament colours;
/// the new colour when one was picked.
fn color_button(ui: &mut egui::Ui, key: &str, cur: [u8; 3], tip: &str, official: &[(String, [u8; 3])]) -> Option<([u8; 3], bool)> {
    let (r, resp) = ui.allocate_exact_size(vec2(36.0, 32.0), Sense::click());
    let p = ui.painter();
    p.rect_filled(r, 1.0, if resp.hovered() { HOVER_BG } else { Color32::from_rgb(250, 250, 250) });
    p.rect_stroke(r, 1.0, Stroke::new(1.0_f32, super::dlgkit::LINE), StrokeKind::Inside);
    let sw = r.shrink2(vec2(9.0, 7.0));
    p.rect_filled(sw, 3.0, Color32::from_rgb(cur[0], cur[1], cur[2]));
    p.rect_stroke(sw, 3.0, Stroke::new(1.0_f32, Color32::from_rgb(120, 126, 132)), StrokeKind::Inside);
    let id = ui.id().with(("pr_color_pop", key));
    let resp = resp.on_hover_text(tip);
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    let mut out = None;
    egui::popup_below_widget(ui, id, &resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
        ui.set_min_width(220.0);
        if !official.is_empty() {
            ui.label(egui::RichText::new("Farben dieses Filaments").size(12.0).color(LABEL));
            ui.horizontal_wrapped(|ui| {
                ui.set_max_width(260.0);
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for (name, c) in official {
                    let (r, rs) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                    let sel = cur == *c;
                    ui.painter().rect_filled(r.shrink(1.0), 11.0, Color32::from_rgb(c[0], c[1], c[2]));
                    ui.painter().rect_stroke(r.shrink(1.0), 11.0, Stroke::new(if sel { 2.0_f32 } else { 1.0 }, if sel { SEL_BORDER } else { BORDER }), StrokeKind::Inside);
                    if rs.on_hover_text(name.as_str()).clicked() {
                        out = Some((*c, true));
                    }
                }
            });
            ui.add_space(4.0);
        }
        ui.label(egui::RichText::new(tip).size(12.0).color(LABEL));
        ui.horizontal_wrapped(|ui| {
            ui.set_max_width(220.0);
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for (name, c) in printers::COLORS {
                let (r, rs) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                let sel = cur == *c;
                ui.painter().rect_filled(r.shrink(1.0), 4.0, Color32::from_rgb(c[0], c[1], c[2]));
                ui.painter().rect_stroke(r.shrink(1.0), 4.0, Stroke::new(if sel { 2.0_f32 } else { 1.0 }, if sel { SEL_BORDER } else { BORDER }), StrokeKind::Inside);
                if rs.on_hover_text(*name).clicked() {
                    out = Some((*c, true));
                }
            }
        });
        let mut c = cur;
        ui.horizontal(|ui| {
            ui.label("Eigene Farbe");
            if ui.color_edit_button_srgb(&mut c).changed() {
                out = Some((c, false));
            }
        });
    });
    out
}

fn template_num(v: f64) -> String {
    crate::slicer::template::fmt_num((v * 10.0).round() / 10.0)
}

fn pause_text(st: &gcode::Stats) -> String {
    if st.pauses == 0 {
        gcode::fmt_time(st.time)
    } else {
        format!("{} (davon {} Pause)", gcode::fmt_time(st.time), gcode::fmt_time(st.pause_time))
    }
}

/// Marker colour of a layer event.
fn event_color(e: &LayerEvent) -> Color32 {
    match e.kind {
        EventKind::FilamentChange => Color32::from_rgb(e.color[0], e.color[1], e.color[2]),
        EventKind::Pause => Color32::from_rgb(232, 140, 20),
        EventKind::Custom => Color32::from_rgb(120, 126, 134),
    }
}

/// "12, 30-32" (1-based, as on the slider) → layer indices 11, 29, 30, 31. Layer 1 cannot
/// have an event before it.
pub fn parse_layers(text: &str, layers: Option<usize>) -> Result<Vec<usize>, String> {
    let mut out = vec![];
    for tok in text.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|t| !t.is_empty()) {
        let num = |t: &str| t.trim().parse::<usize>().map_err(|_| format!("„{}“ ist keine Schichtnummer.", t.trim()));
        let (a, b) = match tok.split_once('-') {
            Some((a, b)) => (num(a)?, num(b)?),
            None => {
                let n = num(tok)?;
                (n, n)
            }
        };
        let (a, b) = (a.min(b), a.max(b));
        if a < 2 {
            return Err("Vor der ersten Schicht geht nichts – Schicht 2 oder höher wählen.".into());
        }
        if let Some(nl) = layers {
            if b > nl {
                return Err(format!("Schicht {} gibt es nicht, der Druck hat {} Schichten.", b, nl));
            }
        }
        if b - a > 2000 {
            return Err("Zu viele Schichten auf einmal.".into());
        }
        out.extend((a..=b).map(|n| n - 1));
    }
    if out.is_empty() {
        return Err("Bitte eine oder mehrere Schichten angeben, z. B. 12 oder 12, 30-32.".into());
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// One line about what the support analysis found, for the status bar and the panel.
fn support_summary(r: &Ready) -> Option<String> {
    let rep = &r.sliced.plan.support;
    let q = &r.settings.process;
    let mut parts = vec![];
    if q.support && rep.tips > 0 && q.support_style == SupportStyle::Pillars {
        parts.push(format!("{} Säulen", rep.tips));
        if rep.on_part > 0 {
            parts.push(format!("{} davon stehen auf dem Teil", rep.on_part));
        }
    } else if q.support && rep.tips > 0 {
        parts.push(format!("{} Baumspitzen, zu {} Stämmen zusammengeführt", rep.tips, rep.on_bed + rep.on_part));
        if rep.on_part > 0 {
            parts.push(format!("{} davon stehen auf dem Teil", rep.on_part));
        }
    }
    if rep.bridges > 0 && q.support_smart_bridges {
        parts.push(format!("{} Brücke(n) bis {:.0} mm ohne Stützen", rep.bridges, q.bridge_max));
    }
    if q.support && !rep.needs_support() {
        parts.push("das Teil braucht eigentlich keine Stützen".into());
    }
    (!parts.is_empty()).then(|| format!("Stützen: {}.", parts.join(", ")))
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n - 1).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beads_follow_moves() {
        let mut moves = vec![];
        let mk = |a: [f32; 3], b: [f32; 3], kind: Kind| gcode::Move { a, b, kind, role: Role::OuterWall, width: 0.4, height: 0.2, speed: 50.0, fan: 0.0, temp: 200.0, e: 0.1, layer: 0, t: 0.0, tool: 0 };
        moves.push(mk([0.0, 0.0, 0.2], [10.0, 0.0, 0.2], Kind::Extrude));
        moves.push(mk([10.0, 0.0, 0.2], [10.0, 10.0, 0.2], Kind::Extrude));
        moves.push(mk([10.0, 10.0, 0.2], [20.0, 20.0, 0.2], Kind::Travel));
        moves.push(mk([20.0, 20.0, 0.2], [30.0, 20.0, 0.2], Kind::Extrude));
        let b = build_beads(&moves);
        // two runs: 3 points and 2 points, 4 corners each
        assert_eq!(b.pos.len() / 3, (3 + 2) * 4);
        assert_eq!(b.point_move.len(), 5);
        // caps (2 × 6) + 4 quads (24) per segment
        assert_eq!(b.idx.len(), 2 * 12 + 3 * 24);
        assert_eq!(b.idx_before[0], 0);
        assert_eq!(b.idx_before[4] as usize, b.idx.len());
        assert!(b.idx_before[1] > b.idx_before[0] && b.idx_before[2] == b.idx_before[3]);
        assert_eq!(b.travel.len(), 6);
        assert!(b.idx.iter().all(|&i| (i as usize) < b.pos.len() / 3));
    }
}
