//! Filament im 3D-Druck: every filament is shown on its spool hanging at the side of the
//! printer model, its strand running over the top into the print head. Choosing another
//! filament swaps the spool in an animation: the camera flies in from the user's view, the
//! strand is pulled out of the head and wound back, the spool is put back on the storage shelf
//! beside the printer, the new one taken from there and hung up, its strand pulled in to the
//! head, and the camera flies back to the user's view.
//!
//! The spools of `assets/Filaments/Bambu-lab` share one geometry (`Spool_Shell.swm`,
//! `Spool_Filament.swm`); `catalog.json` holds every filament's colours and finish.

use super::print_gl::{self as pgl, Buf};
use super::print_models;
use super::*;
use crate::slicer::config::Filament;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Sense};
use eframe::glow::{self, HasContext};
use glam::{Mat3, Mat4, Quat, Vec3};
use std::sync::OnceLock;

// ---------------------------------------------------------------- catalogue

/// One filament and colour of the catalogue (one spool model in assets/Filaments).
pub struct Variant {
    pub id: String,
    /// product line, e.g. "PLA Basic" (the preset is "Bambu Lab " + line)
    pub line: String,
    pub color: String,
    pub code: String,
    /// sRGB colours: one, or two for gradient and multi-colour filament
    pub hex: Vec<[u8; 3]>,
    pub metallic: f32,
    pub roughness: f32,
}

fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// Every spool of the catalogue (empty when the assets are missing).
pub fn catalog() -> &'static [Variant] {
    static LIST: OnceLock<Vec<Variant>> = OnceLock::new();
    LIST.get_or_init(|| {
        let Some(root) = print_models::assets_root() else { return vec![] };
        let Ok(text) = std::fs::read_to_string(root.join("Filaments/catalog.json")) else { return vec![] };
        let Ok(js) = serde_json::from_str::<serde_json::Value>(&text) else { return vec![] };
        let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let f = |v: &serde_json::Value, k: &str, d: f64| v.get(k).and_then(|x| x.as_f64()).unwrap_or(d) as f32;
        js.get("variants")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .map(|v| Variant {
                        id: s(v, "id"),
                        line: s(v, "line"),
                        color: s(v, "color"),
                        code: s(v, "code"),
                        hex: v.get("hex").and_then(|h| h.as_array()).map(|h| h.iter().filter_map(|x| parse_hex(x.as_str()?)).collect()).filter(|h: &Vec<[u8; 3]>| !h.is_empty()).unwrap_or_else(|| vec![[128, 128, 128]]),
                        metallic: f(v, "metallic", 0.0),
                        roughness: f(v, "roughness", 0.4),
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

pub fn variant(id: &str) -> Option<&'static Variant> {
    if id.is_empty() {
        return None;
    }
    catalog().iter().find(|v| v.id == id)
}

/// The colours of a product line.
pub fn line_variants(line: &str) -> Vec<&'static Variant> {
    catalog().iter().filter(|v| v.line == line).collect()
}

/// The colour of `line` closest to `rgb`.
pub fn closest(line: &str, rgb: [u8; 3]) -> Option<&'static Variant> {
    let d = |c: [u8; 3]| (0..3).map(|i| (c[i] as i32 - rgb[i] as i32).pow(2)).sum::<i32>();
    line_variants(line).into_iter().min_by_key(|v| d(v.hex[0]))
}

/// The catalogue spool of a filament, or None for a plain one.
pub fn spool_of(f: &Filament) -> Option<&'static Variant> {
    variant(&f.spool).filter(|v| f.line() == Some(v.line.as_str()))
}

/// How a filament looks on its spool: two colours (sRGB 0..1), metallic, roughness.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub metal: f32,
    pub rough: f32,
}

fn c01(c: [u8; 3]) -> [f32; 3] {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]
}

impl Look {
    pub fn of(f: &Filament) -> Look {
        match spool_of(f) {
            Some(v) => Look { a: c01(v.hex[0]), b: c01(*v.hex.last().unwrap_or(&v.hex[0])), metal: v.metallic, rough: v.roughness.max(0.12) },
            None => Look { a: c01(f.color), b: c01(f.color), metal: 0.0, rough: 0.4 },
        }
    }
    fn of_variant(v: &Variant) -> Look {
        Look { a: c01(v.hex[0]), b: c01(*v.hex.last().unwrap_or(&v.hex[0])), metal: v.metallic, rough: v.roughness.max(0.12) }
    }
}

// ---------------------------------------------------------------- where things are

/// Spool geometry (mm): outer radius of the full winding, half the spool's width.
const WIND_R: f32 = 89.0;
const SPOOL_HALF_W: f32 = 33.5;
/// Strand radius (a little thicker than 1.75 mm, so it reads from further away).
const STRAND_R: f32 = 1.3;

/// Storage shelf: 3 boards of 7 spools, standing on the floor right of the printer.
const SHELF_W: f32 = 680.0;
const SHELF_D: f32 = 240.0;
const BOARDS: [f32; 4] = [30.0, 270.0, 510.0, 750.0];
const BOARD_T: f32 = 18.0;
const ROWS: usize = 3;
const COLS: usize = 7;
const PITCH: f32 = 86.0;

/// Where the spool, the shelf and the strand are around the printer model (world, Y up).
#[derive(Clone, Copy, Debug)]
pub struct Stage {
    /// nozzle tip in the print head
    pub head: Vec3,
    /// centre of the spool on its holder at the printer's right side (axis along X)
    pub holder: Vec3,
    /// x of the printer's right side, y of its top
    pub side: f32,
    pub top: f32,
    /// floor centre of the shelf
    pub shelf: Vec3,
}

impl Stage {
    /// The strand's path from the top of the spool over the printer into the head.
    fn path(&self) -> Vec<Vec3> {
        let h = self.head;
        let y = self.top + 35.0;
        let pts = [
            self.holder + Vec3::new(0.0, WIND_R, 0.0),
            Vec3::new(self.side - 10.0, y, self.holder.z),
            Vec3::new(h.x, y, h.z),
            Vec3::new(h.x, h.y + 70.0, h.z),
            Vec3::new(h.x, h.y + 25.0, h.z),
        ];
        rounded(&pts, 45.0)
    }
    fn slot(&self, i: usize) -> Vec3 {
        self.shelf + slot_local(i)
    }
    /// world corners of what stays shown beside the printer (spool and holder)
    pub fn extent(&self) -> [Vec3; 2] {
        [self.holder - Vec3::new(SPOOL_HALF_W + 10.0, 102.0, 102.0), self.holder + Vec3::new(SPOOL_HALF_W + 60.0, 102.0, 102.0)]
    }
}

fn slot_local(i: usize) -> Vec3 {
    let (r, c) = (i / COLS, i % COLS);
    let x0 = -SHELF_W / 2.0 + BOARD_T + 12.0 + SPOOL_HALF_W;
    Vec3::new(x0 + c as f32 * PITCH, BOARDS[r] + BOARD_T + 101.0, 0.0)
}

/// A polyline with its inner corners rounded off (radius r), sampled densely.
fn rounded(p: &[Vec3], r: f32) -> Vec<Vec3> {
    let mut out = vec![p[0]];
    for i in 1..p.len() - 1 {
        let (a, b, c) = (p[i - 1], p[i], p[i + 1]);
        let rin = r.min(a.distance(b) * 0.45);
        let rout = r.min(b.distance(c) * 0.45);
        let s = b + (a - b).normalize_or_zero() * rin;
        let e = b + (c - b).normalize_or_zero() * rout;
        out.push(s);
        for k in 1..12 {
            let u = k as f32 / 12.0;
            out.push(s * (1.0 - u) * (1.0 - u) + b * (2.0 * u * (1.0 - u)) + e * (u * u));
        }
        out.push(e);
    }
    out.push(*p.last().unwrap());
    // even spacing, so the strand's tip moves evenly
    let mut res = vec![out[0]];
    for w in out.windows(2) {
        let n = (w[0].distance(w[1]) / 6.0).ceil().max(1.0) as usize;
        for k in 1..=n {
            res.push(w[0].lerp(w[1], k as f32 / n as f32));
        }
    }
    res
}

fn length(p: &[Vec3]) -> f32 {
    p.windows(2).map(|w| w[0].distance(w[1])).sum()
}

/// The first `len` mm of the path, and its end.
fn cut(p: &[Vec3], len: f32) -> (Vec<Vec3>, Vec3) {
    let mut out = vec![p[0]];
    let mut left = len.max(0.0);
    for w in p.windows(2) {
        let d = w[0].distance(w[1]);
        if d >= left {
            let e = w[0].lerp(w[1], if d > 0.0 { left / d } else { 0.0 });
            out.push(e);
            return (out, e);
        }
        left -= d;
        out.push(w[1]);
    }
    let e = *out.last().unwrap();
    (out, e)
}

// ---------------------------------------------------------------- timeline

const F_IN: f32 = 1.6;
const F_UNLOAD: f32 = 4.4;
const F_OLD_FLY: f32 = 4.8;
const F_OLD_SLIDE: f32 = 7.0;
const F_NEW_OUT: f32 = 7.6;
const F_NEW_FLY: f32 = 8.2;
const F_LOAD: f32 = 10.4;
const F_LOADED: f32 = 13.4;
const F_END: f32 = 14.0;
const F_RETURN: f32 = 2.2;
/// how far a spool comes out of the shelf before it flies
const PULL: f32 = 280.0;

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn ease(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

fn span(t: f32, a: f32, b: f32) -> f32 {
    ((t - a) / (b - a)).clamp(0.0, 1.0)
}

fn bezier(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, u: f32) -> Vec3 {
    let v = 1.0 - u;
    p0 * (v * v * v) + p1 * (3.0 * v * v * u) + p2 * (3.0 * v * u * u) + p3 * (u * u * u)
}

/// A camera between two shots: target, orientation (right, up, back), half the height it
/// shows at the target, lens angle.
#[derive(Clone, Copy, Debug)]
struct Shot {
    tg: Vec3,
    rot: Quat,
    h: f32,
    fov: f32,
}

const FOV: f32 = 0.5235988; // 30°
const FLAT: f32 = 0.0261799; // 1.5°: as good as orthographic

fn look_rot(eye: Vec3, tg: Vec3) -> Quat {
    let back = (eye - tg).normalize_or(Vec3::Z);
    let right = Vec3::Y.cross(back).normalize_or(Vec3::X);
    let up = back.cross(right);
    Quat::from_mat3(&Mat3::from_cols(right, up, back)).normalize()
}

impl Shot {
    fn look(eye: Vec3, tg: Vec3) -> Shot {
        Shot { tg, rot: look_rot(eye, tg), h: (eye - tg).length() * (FOV / 2.0).tan(), fov: FOV }
    }
    /// `u` for place and framing, `uf` for the lens.
    fn mix(a: Shot, b: Shot, u: f32, uf: f32) -> Shot {
        Shot { tg: a.tg.lerp(b.tg, u), rot: a.rot.slerp(b.rot, u), h: (a.h.max(1e-3).ln() * (1.0 - u) + b.h.max(1e-3).ln() * u).exp(), fov: a.fov + (b.fov - a.fov) * uf }
    }
    fn matrices(&self, aspect: f32) -> (Mat4, Mat4) {
        let d = self.h / (self.fov / 2.0).tan();
        let eye = self.tg + self.rot * Vec3::Z * d;
        let view = Mat4::look_at_rh(eye, self.tg, self.rot * Vec3::Y);
        let proj = Mat4::perspective_rh_gl(self.fov, aspect, (d * 0.02).max(1.0), d + 9000.0);
        (view, proj)
    }
}

pub struct FilAnim {
    pub old: Look,
    pub new: Look,
    pub old_name: String,
    pub new_name: String,
    old_id: String,
    new_id: String,
    pub stage: Stage,
    /// the user's view: target, orientation, half height, perspective
    pub home: Option<(Vec3, Quat, f32, bool)>,
    start: Option<f64>,
    last: f64,
    t: f32,
    cam: Option<(Vec3, Vec3)>,
    ret_from: Option<Shot>,
    pub hold: Option<f32>,
    /// shelf slots: (look, catalogue id); the old spool's slot and the new one's
    slots: Vec<Look>,
    slot_old: usize,
    slot_new: usize,
}

impl FilAnim {
    pub fn new(old: &Filament, new: &Filament, stage: Stage) -> FilAnim {
        let (old_id, new_id) = (spool_of(old).map(|v| v.id.clone()).unwrap_or_default(), spool_of(new).map(|v| v.id.clone()).unwrap_or_default());
        // the shelf: other spools of the catalogue around the two being swapped
        let cat = catalog();
        let mut slots: Vec<Look> = vec![];
        let others: Vec<&Variant> = cat.iter().filter(|v| v.id != old_id && v.id != new_id).collect();
        let n = ROWS * COLS;
        for i in 0..n {
            let look = if others.is_empty() {
                Look { a: [0.6; 3], b: [0.6; 3], metal: 0.0, rough: 0.4 }
            } else {
                Look::of_variant(others[(i * 37 + 11) % others.len()])
            };
            slots.push(look);
        }
        let (slot_old, slot_new) = (COLS + 2, COLS + 5);
        FilAnim {
            old: Look::of(old),
            new: Look::of(new),
            old_name: short(old),
            new_name: short(new),
            old_id,
            new_id,
            stage,
            home: None,
            start: None,
            last: 0.0,
            t: 0.0,
            cam: None,
            ret_from: None,
            hold: None,
            slots,
            slot_old,
            slot_new,
        }
    }

    fn total(&self) -> f32 {
        F_END + if self.home.is_some() { F_RETURN } else { 0.4 }
    }
    fn finished(&self) -> bool {
        self.hold.is_none() && self.t >= self.total()
    }
    fn returning(&self) -> f32 {
        span(self.t, F_END, F_END + F_RETURN)
    }
    /// Shelf scale: it comes up while the camera flies in and goes while it flies back.
    fn shelf_scale(&self) -> f32 {
        if self.home.is_none() {
            return 1.0;
        }
        ease(span(self.t, 0.0, 1.3)) * (1.0 - ease(span(self.returning(), 0.3, 1.0)))
    }

    /// Strand of each spool: how much of the path it fills (0..1).
    fn fill(&self, t: f32) -> (f32, f32) {
        let old = 1.0 - smooth(span(t, F_IN, F_UNLOAD));
        let new = smooth(span(t, F_LOAD, F_LOADED));
        (old, new)
    }

    /// Spool centres and their turn about the axis.
    fn spools(&self, t: f32) -> ((Vec3, f32), (Vec3, f32)) {
        let st = &self.stage;
        let len = length(&st.path());
        let (fo, fnew) = self.fill(t);
        let so = st.slot(self.slot_old);
        let sn = st.slot(self.slot_new);
        let front = Vec3::new(0.0, 0.0, PULL);
        let old = if t < F_OLD_FLY {
            (st.holder, -fo * len / WIND_R)
        } else if t < F_OLD_SLIDE {
            let u = smooth(span(t, F_OLD_FLY, F_OLD_SLIDE));
            let p = bezier(st.holder, st.holder + Vec3::new(60.0, 220.0, 260.0), so + front + Vec3::new(-80.0, 200.0, 120.0), so + front, u);
            (p, -u * 3.0)
        } else {
            let u = smooth(span(t, F_OLD_SLIDE, F_NEW_OUT));
            ((so + front).lerp(so, u), -3.0)
        };
        let new = if t < F_NEW_OUT {
            (sn, 0.0)
        } else if t < F_NEW_FLY {
            let u = smooth(span(t, F_NEW_OUT, F_NEW_FLY));
            (sn.lerp(sn + front, u), 0.0)
        } else if t < F_LOAD {
            let u = smooth(span(t, F_NEW_FLY, F_LOAD));
            let p = bezier(sn + front, sn + front + Vec3::new(-60.0, 220.0, 120.0), st.holder + Vec3::new(80.0, 220.0, 260.0), st.holder, u);
            (p, u * 3.0)
        } else {
            (st.holder, 3.0 - fnew * len / WIND_R)
        };
        (old, new)
    }

    /// The strand being pulled in or out: its points and tip.
    fn strand(&self, t: f32) -> Option<(Vec<Vec3>, Vec3, Look)> {
        let path = self.stage.path();
        let len = length(&path);
        let (fo, fnew) = self.fill(t);
        if t < F_OLD_FLY {
            let (p, e) = cut(&path, fo * len);
            (fo > 0.001).then_some((p, e, self.old))
        } else if t >= F_LOAD {
            let (p, e) = cut(&path, fnew * len);
            (fnew > 0.001).then_some((p, e, self.new))
        } else {
            None
        }
    }

    /// Where the camera wants to be: (target, eye).
    fn goal(&self, t: f32) -> (Vec3, Vec3) {
        let st = &self.stage;
        let holder_view = {
            let tg = st.holder + Vec3::new(-60.0, 40.0, 0.0);
            (tg, tg + Vec3::new(300.0, 160.0, 650.0))
        };
        let tip_view = |tip: Vec3| (tip, tip + Vec3::new(240.0, 130.0, 520.0));
        let spool_view = |p: Vec3| (p, p + Vec3::new(330.0, 190.0, 820.0));
        let shelf_c = st.shelf + Vec3::new(0.0, 420.0, 0.0);
        let shelf_view = (shelf_c, shelf_c + Vec3::new(260.0, 160.0, 1550.0));
        let ((po, _), (pn, _)) = self.spools(t);
        let blend = |a: (Vec3, Vec3), b: (Vec3, Vec3), u: f32| (a.0.lerp(b.0, u), a.1.lerp(b.1, u));
        if t < F_IN {
            holder_view
        } else if t < F_UNLOAD {
            let tip = self.strand(t).map(|s| s.1).unwrap_or(st.holder);
            blend(tip_view(tip), holder_view, ease(span(t, F_UNLOAD - 0.6, F_UNLOAD)))
        } else if t < F_OLD_FLY {
            holder_view
        } else if t < F_NEW_OUT {
            blend(spool_view(po), shelf_view, ease(span(t, F_OLD_SLIDE - 0.6, F_NEW_OUT)))
        } else if t < F_NEW_FLY {
            blend(shelf_view, spool_view(pn), ease(span(t, F_NEW_OUT, F_NEW_FLY)))
        } else if t < F_LOAD {
            spool_view(pn)
        } else if t < F_LOADED {
            let tip = self.strand(t).map(|s| s.1).unwrap_or(st.holder);
            tip_view(tip)
        } else {
            let tg = st.head + Vec3::new(0.0, 40.0, 0.0);
            (tg, tg + Vec3::new(160.0, 70.0, 400.0))
        }
    }

    fn step(&mut self, now: f64) {
        let start = *self.start.get_or_insert(now);
        let t = self.hold.unwrap_or((now - start) as f32);
        let dt = ((now - self.last) as f32).clamp(0.0, 0.1);
        self.last = now;
        self.t = t;
        if t < F_IN {
            self.cam = None;
            return;
        }
        let goal = self.goal(t);
        if t >= F_END && self.home.is_some() {
            if self.ret_from.is_none() {
                let (tg, eye) = self.cam.unwrap_or(goal);
                self.ret_from = Some(Shot::look(eye, tg));
            }
            return;
        }
        self.cam = Some(match self.cam {
            None => self.goal(F_IN),
            Some((ct, ce)) => {
                let k = 1.0 - (-dt * 3.5).exp();
                (ct.lerp(goal.0, k), ce.lerp(goal.1, k))
            }
        });
    }

    fn home_shot(&self) -> Option<Shot> {
        let (tg, rot, h, persp) = self.home?;
        Some(Shot { tg, rot, h, fov: if persp { FOV } else { FLAT } })
    }

    fn matrices(&self, aspect: f32) -> (Mat4, Mat4) {
        let t = self.t;
        if let (Some(home), true) = (self.home_shot(), t < F_IN) {
            // fly in from the user's view to the spool
            let (tg, eye) = self.goal(F_IN);
            let u = ease(span(t, 0.0, F_IN));
            return Shot::mix(home, Shot::look(eye, tg), u, ease(span(u, 0.0, 0.65))).matrices(aspect);
        }
        if let (Some(home), Some(from), true) = (self.home_shot(), self.ret_from, t >= F_END) {
            let u = ease(self.returning());
            return Shot::mix(from, home, u, ease(span(u, 0.35, 1.0))).matrices(aspect);
        }
        let (tg, eye) = self.cam.unwrap_or_else(|| self.goal(t.max(F_IN)));
        Shot::look(eye, tg).matrices(aspect)
    }

    fn caption(&self) -> String {
        let t = self.t;
        if t < F_UNLOAD {
            format!("{} wird aus dem Druckkopf gezogen …", self.old_name)
        } else if t < F_NEW_OUT {
            format!("{} kommt zurück ins Regal", self.old_name)
        } else if t < F_LOAD {
            format!("{} wird aus dem Regal genommen", self.new_name)
        } else if t < F_LOADED {
            format!("{} wird eingezogen …", self.new_name)
        } else {
            "Filament geladen ✓".into()
        }
    }

    /// Everything to draw.
    fn frame(&self, view: Mat4, proj: Mat4) -> FilFrame {
        let t = self.t;
        let st = &self.stage;
        let ((po, ao), (pn, an)) = self.spools(t);
        let side = Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let spool = |p: Vec3, a: f32| Mat4::from_translation(p) * side * Mat4::from_rotation_z(a);
        let mut items = vec![];
        let mut push_spool = |m: Mat4, look: Look, items: &mut Vec<Item>| {
            items.push(Item { part: Part::Shell, model: m, tint: None });
            items.push(Item { part: Part::Fil, model: m, tint: Some(look) });
        };
        push_spool(spool(po, ao), self.old, &mut items);
        push_spool(spool(pn, an), self.new, &mut items);
        items.push(Item { part: Part::Rod, model: Mat4::from_translation(st.holder) * side, tint: None });
        // the shelf and the spools on it
        let k = self.shelf_scale();
        if k > 0.01 {
            let sm = Mat4::from_translation(st.shelf) * Mat4::from_scale(Vec3::splat(k));
            items.push(Item { part: Part::Shelf, model: sm, tint: None });
            for (i, look) in self.slots.iter().enumerate() {
                if i == self.slot_old || i == self.slot_new {
                    continue;
                }
                push_spool(sm * Mat4::from_translation(slot_local(i)) * side, *look, &mut items);
            }
        }
        let strand = self.strand(t).map(|(p, _, look)| tube(&p, look));
        FilFrame { mvp: proj * view, view, items, strand }
    }
}

fn short(f: &Filament) -> String {
    match spool_of(f) {
        Some(v) => format!("{} {}", v.line, v.color),
        None => f.name.clone(),
    }
}

// ---------------------------------------------------------------- geometry

type Fin = ([f32; 3], f32, f32);
const SHELF_METAL: Fin = ([0.86, 0.87, 0.89], 0.3, 0.45);
const SHELF_WOOD: Fin = ([0.78, 0.64, 0.45], 0.0, 0.7);
const ROD: Fin = ([0.70, 0.71, 0.73], 1.0, 0.3);

#[derive(Default)]
struct Mb(Vec<f32>);

impl Mb {
    fn v(&mut self, p: Vec3, n: Vec3, f: Fin) {
        self.0.extend_from_slice(&[p.x, p.y, p.z, n.x, n.y, n.z, f.0[0], f.0[1], f.0[2], f.1, f.2, 0.0]);
    }
    fn quad(&mut self, a: Vec3, b: Vec3, c: Vec3, d: Vec3, f: Fin) {
        let n = (b - a).cross(c - a).normalize_or_zero();
        for p in [a, b, c, a, c, d] {
            self.v(p, n, f);
        }
    }
    fn cube(&mut self, lo: Vec3, hi: Vec3, f: Fin) {
        let c = |x: bool, y: bool, z: bool| Vec3::new(if x { hi.x } else { lo.x }, if y { hi.y } else { lo.y }, if z { hi.z } else { lo.z });
        let (o, l) = (false, true);
        self.quad(c(o, o, l), c(l, o, l), c(l, l, l), c(o, l, l), f);
        self.quad(c(l, o, o), c(o, o, o), c(o, l, o), c(l, l, o), f);
        self.quad(c(l, o, l), c(l, o, o), c(l, l, o), c(l, l, l), f);
        self.quad(c(o, o, o), c(o, o, l), c(o, l, l), c(o, l, o), f);
        self.quad(c(o, l, l), c(l, l, l), c(l, l, o), c(o, l, o), f);
        self.quad(c(o, o, o), c(l, o, o), c(l, o, l), c(o, o, l), f);
    }
    fn cyl(&mut self, base: Vec3, axis: Vec3, r: f32, h: f32, seg: usize, f: Fin) {
        let u = axis.any_orthonormal_vector();
        let w = axis.cross(u);
        let top = base + axis * h;
        let dir = |i: usize| {
            let a = i as f32 / seg as f32 * std::f32::consts::TAU;
            u * a.cos() + w * a.sin()
        };
        for i in 0..seg {
            let (d0, d1) = (dir(i), dir(i + 1));
            let (a, b, c, d) = (base + d0 * r, base + d1 * r, top + d1 * r, top + d0 * r);
            for (p, n) in [(a, d0), (b, d1), (c, d1), (a, d0), (c, d1), (d, d0)] {
                self.v(p, n, f);
            }
            for p in [top, top + d0 * r, top + d1 * r] {
                self.v(p, axis, f);
            }
            for p in [base, base + d1 * r, base + d0 * r] {
                self.v(p, -axis, f);
            }
        }
    }
}

/// The storage shelf, its floor centre at the origin, open to +Z.
fn build_shelf() -> Vec<f32> {
    let mut m = Mb::default();
    let (w, d) = (SHELF_W / 2.0, SHELF_D / 2.0);
    let top = BOARDS[3] + BOARD_T;
    m.cube(Vec3::new(-w, 0.0, -d), Vec3::new(-w + BOARD_T, top, d), SHELF_METAL);
    m.cube(Vec3::new(w - BOARD_T, 0.0, -d), Vec3::new(w, top, d), SHELF_METAL);
    m.cube(Vec3::new(-w, 0.0, -d), Vec3::new(w, top, -d + 6.0), SHELF_METAL);
    for y in BOARDS {
        m.cube(Vec3::new(-w + BOARD_T, y, -d + 6.0), Vec3::new(w - BOARD_T, y + BOARD_T, d), SHELF_WOOD);
    }
    m.0
}

/// The holder's rod, along +Z through the spool's centre (it is turned like the spool).
fn build_rod() -> Vec<f32> {
    let mut m = Mb::default();
    m.cyl(Vec3::new(0.0, 0.0, -SPOOL_HALF_W - 60.0), Vec3::Z, 12.0, SPOOL_HALF_W * 2.0 + 72.0, 28, ROD);
    m.cyl(Vec3::new(0.0, 0.0, SPOOL_HALF_W + 6.0), Vec3::Z, 22.0, 6.0, 28, ROD);
    m.0
}

/// A tube along the strand's points.
fn tube(p: &[Vec3], look: Look) -> Vec<f32> {
    let mut m = Mb::default();
    let f: Fin = (look.a, look.metal, look.rough);
    const SEG: usize = 6;
    let mut prev: Option<(Vec<Vec3>, Vec<Vec3>)> = None;
    let mut ref_up = Vec3::Y;
    for i in 0..p.len() {
        let dir = if i + 1 < p.len() { p[i + 1] - p[i] } else { p[i] - p[i - 1] }.normalize_or(Vec3::X);
        if dir.cross(ref_up).length() < 0.2 {
            ref_up = Vec3::X;
        }
        let u = dir.cross(ref_up).normalize();
        let w = dir.cross(u);
        let ns: Vec<Vec3> = (0..=SEG).map(|k| {
            let a = k as f32 / SEG as f32 * std::f32::consts::TAU;
            u * a.cos() + w * a.sin()
        }).collect();
        let ps: Vec<Vec3> = ns.iter().map(|n| p[i] + *n * STRAND_R).collect();
        if let Some((pp, pn)) = &prev {
            for k in 0..SEG {
                for (q, n) in [(pp[k], pn[k]), (ps[k], ns[k]), (ps[k + 1], ns[k + 1]), (pp[k], pn[k]), (ps[k + 1], ns[k + 1]), (pp[k + 1], pn[k + 1])] {
                    m.v(q, n, f);
                }
            }
        }
        prev = Some((ps, ns));
    }
    m.0
}

/// A spool model turned from Z up (as modelled) to Y up: its axis then lies along Z.
fn spool_mesh(file: &str) -> Vec<f32> {
    let Some(mm) = print_models::assets_root().and_then(|r| print_models::load(&r.join("Filaments/Models").join(file)).ok()) else { return fallback_spool(file) };
    let mut out = mm.opaque.clone();
    for v in out.chunks_exact_mut(print_models::STRIDE) {
        let (y, z) = (v[1], v[2]);
        v[1] = z;
        v[2] = -y;
        let (ny, nz) = (v[4], v[5]);
        v[4] = nz;
        v[5] = -ny;
    }
    out
}

/// Plain discs and a drum when the spool model is missing.
fn fallback_spool(file: &str) -> Vec<f32> {
    let mut m = Mb::default();
    if file.contains("Filament") {
        m.cyl(Vec3::new(0.0, 0.0, -SPOOL_HALF_W + 4.0), Vec3::Z, WIND_R, SPOOL_HALF_W * 2.0 - 8.0, 48, ([0.5; 3], 0.0, 0.4));
    } else {
        for z in [-SPOOL_HALF_W, SPOOL_HALF_W - 3.0] {
            m.cyl(Vec3::new(0.0, 0.0, z), Vec3::Z, 100.0, 3.0, 48, ([0.75; 3], 0.0, 0.4));
        }
    }
    m.0
}

// ---------------------------------------------------------------- OpenGL

const VS: &str = r#"
in vec3 a_pos; in vec3 a_nrm; in vec3 a_col; in vec3 a_mat;
uniform mat4 u_mvp; uniform mat4 u_view; uniform mat4 u_model;
uniform int u_tint; uniform vec3 u_ca; uniform vec3 u_cb; uniform vec2 u_fin;
out vec3 v_nrm; out vec3 v_col; out vec3 v_mat; out vec3 v_vpos;
void main() {
    vec4 wp = u_model * vec4(a_pos, 1.0);
    v_nrm = mat3(u_model) * a_nrm;
    if (u_tint == 1) {
        // two-colour filament changes colour along its length: round the spool
        float k = 0.5 + 0.5 * sin(atan(a_pos.y, a_pos.x));
        v_col = mix(u_ca, u_cb, k);
        v_mat = vec3(u_fin, 0.0);
    } else {
        v_col = a_col; v_mat = a_mat;
    }
    v_vpos = (u_view * wp).xyz;
    gl_Position = u_mvp * wp;
}"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Shell,
    Fil,
    Rod,
    Shelf,
}

struct Item {
    part: Part,
    model: Mat4,
    tint: Option<Look>,
}

pub struct FilFrame {
    mvp: Mat4,
    view: Mat4,
    items: Vec<Item>,
    strand: Option<Vec<f32>>,
}

pub struct FilRenderer {
    prog: glow::Program,
    shell: Buf,
    fil: Buf,
    rod: Buf,
    shelf: Buf,
    strand: Option<Buf>,
}

impl FilRenderer {
    pub fn new(gl: &glow::Context) -> FilRenderer {
        unsafe {
            let prog = pgl::program(gl, VS, &format!("{}{}", pgl::STUDIO_GLSL, pgl::PBR_FS), &["a_pos", "a_nrm", "a_col", "a_mat"]);
            let l = [3, 3, 3, 3];
            FilRenderer {
                prog,
                shell: pgl::float_buf(gl, &spool_mesh("Spool_Shell.swm"), &l),
                fil: pgl::float_buf(gl, &spool_mesh("Spool_Filament.swm"), &l),
                rod: pgl::float_buf(gl, &build_rod(), &l),
                shelf: pgl::float_buf(gl, &build_shelf(), &l),
                strand: None,
            }
        }
    }

    fn paint(&mut self, gl: &glow::Context, f: &FilFrame) {
        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.depth_mask(true);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);
            gl.use_program(Some(self.prog));
            let loc = |n: &str| gl.get_uniform_location(self.prog, n);
            gl.uniform_matrix_4_f32_slice(loc("u_mvp").as_ref(), false, &f.mvp.to_cols_array());
            gl.uniform_matrix_4_f32_slice(loc("u_view").as_ref(), false, &f.view.to_cols_array());
            gl.uniform_1_i32(loc("u_glass").as_ref(), 0);
            let (model, tint, ca, cb, fin) = (loc("u_model"), loc("u_tint"), loc("u_ca"), loc("u_cb"), loc("u_fin"));
            for it in &f.items {
                let b = match it.part {
                    Part::Shell => &self.shell,
                    Part::Fil => &self.fil,
                    Part::Rod => &self.rod,
                    Part::Shelf => &self.shelf,
                };
                gl.uniform_matrix_4_f32_slice(model.as_ref(), false, &it.model.to_cols_array());
                match it.tint {
                    Some(l) => {
                        gl.uniform_1_i32(tint.as_ref(), 1);
                        gl.uniform_3_f32(ca.as_ref(), l.a[0], l.a[1], l.a[2]);
                        gl.uniform_3_f32(cb.as_ref(), l.b[0], l.b[1], l.b[2]);
                        gl.uniform_2_f32(fin.as_ref(), l.metal, l.rough);
                    }
                    None => gl.uniform_1_i32(tint.as_ref(), 0),
                }
                gl.bind_vertex_array(Some(b.vao));
                gl.draw_arrays(glow::TRIANGLES, 0, b.count);
            }
            pgl::free(gl, self.strand.take());
            if let Some(s) = f.strand.as_ref().filter(|s| !s.is_empty()) {
                let b = pgl::float_buf(gl, s, &[3, 3, 3, 3]);
                gl.uniform_1_i32(tint.as_ref(), 0);
                gl.uniform_matrix_4_f32_slice(model.as_ref(), false, &Mat4::IDENTITY.to_cols_array());
                gl.bind_vertex_array(Some(b.vao));
                gl.draw_arrays(glow::TRIANGLES, 0, b.count);
                self.strand = Some(b);
            }
            gl.bind_vertex_array(None);
            gl.use_program(None);
            gl.disable(glow::DEPTH_TEST);
            gl.enable(glow::BLEND);
        }
    }
}

// ---------------------------------------------------------------- the app

impl App {
    /// Where the spool, shelf and strand go around the printer model; None without one.
    pub(super) fn print_fil_stage(&self) -> Option<Stage> {
        let p = &self.print.settings.printer;
        let m = print_models::printer_model(&p.vendor, &p.model).and_then(|f| print_models::load(&f).ok())?;
        let tip = m.nozzle_tip()?;
        let (lo, hi) = m.bbox()?;
        let (bx, by) = p.bed_size();
        // printer frame (Z up, origin front left of the bed) → world (Y up)
        let world = |x: f64, y: f64, z: f64| Vec3::new((x + bx / 2.0) as f32, z as f32, -(y + by / 2.0) as f32);
        let head = world(tip[0], tip[1], tip[2]);
        let side = (hi[0] + bx / 2.0) as f32;
        let (floor, top) = (lo[2] as f32, hi[2] as f32);
        let zmid = world(0.0, (lo[1] + hi[1]) / 2.0, 0.0).z;
        let holder = Vec3::new(side + SPOOL_HALF_W + 26.0, floor + (top - floor) * 0.62, zmid);
        let shelf = Vec3::new(side + 230.0 + SHELF_W / 2.0, floor, zmid);
        Some(Stage { head, holder, side, top, shelf })
    }

    /// Sets the filament: a catalogue filament comes in the colour of its spool closest to
    /// the one before. Swaps the spool on the printer in an animation when it is shown in the
    /// printer model; checks the nozzle afterwards.
    pub fn print_pick_filament(&mut self, mut f: Filament) {
        let old = self.print.settings.filament.clone();
        f.diameter = self.print.settings.printer.filament_diameter;
        match f.line().map(|l| l.to_string()) {
            Some(line) if !line_variants(&line).is_empty() => {
                let keep = spool_of(&old).filter(|v| v.line == line);
                if let Some(v) = keep.or_else(|| closest(&line, old.color)) {
                    f.color = v.hex[0];
                    f.spool = v.id.clone();
                }
            }
            _ => {
                // a plain filament keeps the colour the user picked
                f.color = old.color;
                f.spool.clear();
            }
        }
        self.print_swap_filament(old, f);
    }

    /// A colour was picked: the catalogue spool in that colour, if the filament has one.
    pub fn print_pick_color(&mut self, c: [u8; 3], swatch: bool) {
        let old = self.print.settings.filament.clone();
        let mut f = old.clone();
        f.color = c;
        f.spool = f.line().and_then(|l| line_variants(l).into_iter().find(|v| v.hex[0] == c)).map(|v| v.id.clone()).unwrap_or_default();
        self.print.colors = None;
        self.print.scene = None;
        if swatch {
            self.print_swap_filament(old, f);
        } else {
            self.print.settings.filament = f;
        }
    }

    pub(super) fn print_swap_filament(&mut self, old: Filament, new: Filament) {
        let changed = old.name != new.name || old.color != new.color || old.spool != new.spool;
        self.print.settings.filament = new.clone();
        self.print.colors = None;
        self.print.scene = None;
        // the swap plays in the printer only while "3D-Drucker" is on; off, the spool just changes
        if changed && self.print.in_printer && self.print.fil_anim.is_none() && self.print.nozzle_anim.is_none() {
            if let Some(st) = self.print_fil_stage() {
                self.print.in_printer = true;
                self.print.fil_anim = Some(FilAnim::new(&old, &new, st));
                // the nozzle is checked once the spool is in
                return;
            }
        }
        self.print_nozzle_check();
    }

    /// The camera of the spool swap, while it runs: (view, projection).
    pub(super) fn print_fil_camera(&mut self, now: f64, aspect: f32) -> Option<(Mat4, Mat4)> {
        if !self.print.in_printer {
            return None;
        }
        let st = self.print_fil_stage()?;
        let c = self.camera;
        let home = (c.target.as_vec3(), c.rot.as_quat().normalize(), c.scale as f32, c.perspective);
        let a = self.print.fil_anim.as_mut()?;
        a.stage = st;
        a.home = Some(home);
        a.step(now);
        Some(a.matrices(aspect))
    }

    /// The spool at the printer's side (or the swap) for the print viewport.
    pub(super) fn print_fil_frame(&self, view: Mat4, proj: Mat4) -> Option<(Arc<FilFrame>, bool)> {
        if !self.print.in_printer {
            return None;
        }
        if let Some(a) = &self.print.fil_anim {
            return Some((Arc::new(a.frame(view, proj)), true));
        }
        let st = self.print_fil_stage()?;
        let look = Look::of(&self.print.settings.filament);
        let side = Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let m = Mat4::from_translation(st.holder) * side;
        let items = vec![
            Item { part: Part::Shell, model: m, tint: None },
            Item { part: Part::Fil, model: m, tint: Some(look) },
            Item { part: Part::Rod, model: m, tint: None },
        ];
        let strand = Some(tube(&st.path(), look));
        Some((Arc::new(FilFrame { mvp: proj * view, view, items, strand }), false))
    }

    /// Paints the spool frame and, during the swap, its caption; ends the swap.
    pub(super) fn print_fil_paint(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, rect: Rect, frame: Arc<FilFrame>, anim: bool) {
        let gpu = self.print.fil_gpu.clone();
        let cb = eframe::egui_glow::CallbackFn::new(move |_info, pp| {
            if let Ok(mut g) = gpu.lock() {
                let r = g.get_or_insert_with(|| FilRenderer::new(pp.gl()));
                r.paint(pp.gl(), &frame);
            }
        });
        painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
        if !anim {
            return;
        }
        let Some(a) = self.print.fil_anim.as_ref() else { return };
        let mut skip = overlay(ui, painter, rect, a);
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            skip = true;
        }
        let now = ctx.input(|i| i.time);
        let Some(a) = self.print.fil_anim.as_mut() else { return };
        if a.hold.is_some() && !skip {
            return;
        }
        if skip && a.t < F_END {
            // straight to the flight back
            a.start = Some(now - F_END as f64);
            a.hold = None;
            a.ret_from = None;
            ctx.request_repaint();
            return;
        }
        if !a.finished() {
            ctx.request_repaint();
            return;
        }
        let name = a.new_name.clone();
        self.print.fil_anim = None;
        self.say(format!("3D-Druck: {} ist eingelegt.", name), MsgKind::Success);
        self.print_nozzle_check();
    }
}

/// Caption, progress and the skip button (fading out on the flight back); true when skipped.
fn overlay(ui: &mut egui::Ui, painter: &egui::Painter, rect: Rect, a: &FilAnim) -> bool {
    let fade = (1.0 - ease(a.returning() * 2.5)) * ease(span(a.t, 0.0, 0.6));
    if fade <= 0.0 {
        return false;
    }
    let mut painter = painter.clone();
    painter.multiply_opacity(fade);
    let t = a.t;
    let bar = Rect::from_min_size(pos2(rect.min.x, rect.max.y - 58.0), vec2(rect.width(), 58.0));
    painter.rect_filled(bar, 0.0, Color32::from_black_alpha(140));
    painter.text(pos2(bar.min.x + 20.0, bar.center().y - 6.0), Align2::LEFT_CENTER, a.caption(), FontId::proportional(17.0), Color32::WHITE);
    let pr = Rect::from_min_size(pos2(bar.min.x + 20.0, bar.max.y - 14.0), vec2(rect.width() - 180.0, 4.0));
    painter.rect_filled(pr, 2.0, Color32::from_white_alpha(40));
    painter.rect_filled(Rect::from_min_size(pr.min, vec2(pr.width() * (t / F_END).clamp(0.0, 1.0), 4.0)), 2.0, Color32::from_rgb(60, 150, 240));
    let head = Rect::from_min_size(rect.min + vec2(12.0, 10.0), vec2(380.0, 56.0));
    painter.rect_filled(head, 6.0, Color32::from_black_alpha(120));
    painter.text(head.min + vec2(10.0, 6.0), Align2::LEFT_TOP, "Filamentwechsel", FontId::proportional(20.0), Color32::WHITE);
    painter.text(head.min + vec2(10.0, 32.0), Align2::LEFT_TOP, format!("{}  →  {}", a.old_name, a.new_name), FontId::proportional(13.0), Color32::from_rgb(210, 214, 222));
    let sb = Rect::from_min_size(pos2(bar.max.x - 140.0, bar.center().y - 16.0), vec2(120.0, 32.0));
    let r = ui.interact(sb, egui::Id::new("fil_skip"), if fade > 0.5 { Sense::click() } else { Sense::hover() });
    painter.rect_filled(sb, 6.0, if r.hovered() { Color32::from_white_alpha(70) } else { Color32::from_white_alpha(36) });
    painter.text(sb.center(), Align2::CENTER_CENTER, "Überspringen", FontId::proportional(14.0), Color32::WHITE);
    r.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage() -> Stage {
        Stage { head: Vec3::new(150.0, 180.0, -120.0), holder: Vec3::new(400.0, 250.0, -130.0), side: 340.0, top: 420.0, shelf: Vec3::new(910.0, 0.0, -130.0) }
    }

    #[test]
    fn catalogue_reads_every_spool() {
        let c = catalog();
        if print_models::assets_root().is_some_and(|r| r.join("Filaments/catalog.json").is_file()) {
            assert!(c.len() >= 277);
            let lines: std::collections::HashSet<&str> = c.iter().map(|v| v.line.as_str()).collect();
            // every product line has a preset
            for l in lines {
                assert!(crate::slicer::printers::filament_presets().iter().any(|f| f.line() == Some(l)), "{}", l);
            }
        }
    }

    #[test]
    fn strand_runs_from_spool_to_head_and_back() {
        let pla = crate::slicer::printers::filament_presets()[0].clone();
        let mut petg = pla.clone();
        petg.color = [10, 120, 200];
        let a = FilAnim::new(&pla, &petg, stage());
        let path = a.stage.path();
        assert!(path[0].distance(a.stage.holder) < WIND_R + 1.0);
        assert!(path.last().unwrap().distance(a.stage.head) < 30.0);
        // loaded at the start, out after unloading, in again at the end
        assert!(a.strand(F_IN).is_some_and(|s| s.1.distance(*path.last().unwrap()) < 1.0));
        assert!(a.strand(F_UNLOAD - 0.01).is_none_or(|s| s.1.distance(path[0]) < 20.0));
        assert!(a.strand(F_UNLOAD + 0.1).is_none());
        assert!(a.strand(F_LOADED).is_some_and(|s| s.1.distance(*path.last().unwrap()) < 1.0));
        // the old spool ends in its slot, the new one on the holder
        let ((po, _), (pn, _)) = a.spools(F_END);
        assert!(po.distance(a.stage.slot(a.slot_old)) < 1e-3);
        assert!(pn.distance(a.stage.holder) < 1e-3);
        let ((po, _), (pn, _)) = a.spools(0.0);
        assert!(po.distance(a.stage.holder) < 1e-3 && pn.distance(a.stage.slot(a.slot_new)) < 1e-3);
    }
}
