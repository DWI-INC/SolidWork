//! Nozzle-Wechsel im 3D-Druck: abrasive filament (CF, GF, glow) needs a wear-resistant nozzle.
//! A dialog shows the nozzles side by side; the one chosen is then swapped in an animation:
//! the camera follows the new nozzle from its rack to the print head, the old one is unscrewed
//! and pushed aside, the new one screwed in, and the camera flies the old one back to the rack.

use super::print_gl::{self as pgl, Buf};
use super::print_models;
use super::*;
use crate::slicer::config::{Filament, NozzleKind, NOZZLE_MISMATCH};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind};
use eframe::glow::{self, HasContext};
use glam::{Mat3, Mat4, Quat, Vec3};

// ---------------------------------------------------------------- dialog

/// The nozzle picker: the nozzles side by side, the one chosen gets swapped in.
pub struct NozzleDlg {
    pub sel: NozzleKind,
    /// why it opened (filament that does not fit), shown in red
    pub why: Option<String>,
    tex: Vec<(NozzleKind, egui::TextureHandle)>,
}

impl NozzleDlg {
    /// Opens with the best nozzle for `f` chosen (the installed one when it fits).
    pub fn new(cur: NozzleKind, f: &Filament, why: Option<String>) -> NozzleDlg {
        NozzleDlg { sel: if cur.fits(f) { cur } else { recommended(f) }, why, tex: vec![] }
    }
}

/// The nozzle suggested for a filament.
pub fn recommended(f: &Filament) -> NozzleKind {
    if f.abrasive() {
        NozzleKind::RubyTip
    } else {
        NozzleKind::Brass
    }
}

fn picture(k: NozzleKind) -> Option<egui::ColorImage> {
    let p = print_models::assets_root()?.join("Nozzles/IMGS").join(format!("{}_View.jpg", k.asset()));
    let img = image::open(p).ok()?.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()))
}

fn model(k: NozzleKind) -> Option<std::sync::Arc<print_models::ModelMesh>> {
    let p = print_models::assets_root()?.join("Nozzles/Models").join(format!("{}.swm", k.asset()));
    print_models::load(&p).ok()
}

// ---------------------------------------------------------------- animation timeline

/// Phase starts (seconds).
const T_FLY: f32 = 1.1;
const T_UNSCREW: f32 = 3.5;
const T_ASIDE: f32 = 5.9;
const T_IN: f32 = 6.8;
const T_SCREW: f32 = 7.7;
const T_DONE: f32 = 10.1;
const T_BACK: f32 = 10.8;
const T_DOWN: f32 = 13.4;
const T_END: f32 = 15.2;
/// after the swap the camera flies back into the view the user had
const RETURN: f32 = 2.2;

/// Turns to screw an M6×1 nozzle fully in or out, and how far it travels.
const TURNS: f32 = 6.0;
const THREAD: f32 = 7.0;

const SLOT_GAP: f32 = 18.0;
const TRAY: Vec3 = Vec3::new(-96.0, -46.0, 58.0);
const PARK_NEW: Vec3 = Vec3::new(24.0, -11.0, 15.0);
const PARK_OLD: Vec3 = Vec3::new(-25.0, -11.0, 15.0);
const LIFT: f32 = 24.0;
/// height of the rack standing on the build plate
const RACK_H: f32 = 8.0;

pub struct NozzleAnim {
    pub from: NozzleKind,
    pub to: NozzleKind,
    start: Option<f64>,
    last: f64,
    /// camera (target, eye), following smoothly
    cam: Option<(Vec3, Vec3)>,
    /// stand still at this time (demo screenshots)
    pub hold: Option<f32>,
    /// world position of the nozzle tip in the print head, and of the rack's top centre
    pub head: Vec3,
    pub rack: Vec3,
    /// played in the 3D model of the printer (else in a scene of its own)
    pub in_printer: bool,
    /// current time (s) and camera, updated by `step`
    t: f32,
    /// the user's view to fly back to (in the printer): target, orientation, half height
    /// of the view at the target, perspective
    pub home: Option<(Vec3, Quat, f32, bool)>,
    /// the camera when the flight back began
    ret_from: Option<(Vec3, Vec3)>,
}

/// Camera orientation (right, up, back as columns) looking from `eye` at `tg`, Y up.
fn look_rot(eye: Vec3, tg: Vec3) -> Quat {
    let back = (eye - tg).normalize_or(Vec3::Z);
    let right = Vec3::Y.cross(back).normalize_or(Vec3::X);
    let up = back.cross(right);
    Quat::from_mat3(&Mat3::from_cols(right, up, back)).normalize()
}

/// Smooth start and end.
fn ease(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

impl NozzleAnim {
    pub fn new(from: NozzleKind, to: NozzleKind) -> NozzleAnim {
        NozzleAnim { from, to, start: None, last: 0.0, cam: None, hold: None, head: Vec3::ZERO, rack: TRAY, in_printer: false, t: 0.0, home: None, ret_from: None }
    }
}

/// Where nozzle `k` stands in the rack whose top centre is `rack`.
fn slot_of(rack: Vec3, k: NozzleKind) -> Vec3 {
    let i = NozzleKind::ALL.iter().position(|x| *x == k).unwrap_or(0) as f32;
    // a nozzle stands on its hex: the tip (origin) 2 mm down in the hole
    Vec3::new(rack.x + (i - 2.0) * SLOT_GAP, rack.y - 2.0, rack.z)
}

impl NozzleAnim {
    /// Advances the clock and the camera; returns the time.
    fn step(&mut self, now: f64) -> f32 {
        let start = *self.start.get_or_insert(now);
        let t = self.hold.unwrap_or((now - start) as f32);
        let dt = ((now - self.last) as f32).clamp(0.0, 0.1);
        self.last = now;
        let p = pose(self, t);
        let goal = camera_goal(self, t, &p);
        if t >= T_END && self.home.is_some() {
            // the flight back starts from wherever the camera is
            if self.ret_from.is_none() {
                self.ret_from = Some(self.cam.unwrap_or(goal));
            }
            self.t = t;
            return t;
        }
        self.cam = Some(match self.cam {
            None => goal,
            Some((ct, ce)) => {
                let k = 1.0 - (-dt * 4.5).exp();
                (ct.lerp(goal.0, k), ce.lerp(goal.1, k))
            }
        });
        self.t = t;
        t
    }
    fn finished(&self) -> bool {
        self.hold.is_none() && self.t >= T_END + if self.home.is_some() { RETURN } else { 0.4 }
    }
    /// How far the flight back is (0..1).
    fn returning(&self) -> f32 {
        if self.home.is_some() {
            span(self.t, T_END, T_END + RETURN)
        } else {
            0.0
        }
    }
    /// View and projection of the animation camera.
    fn matrices(&self, aspect: f32) -> (Mat4, Mat4) {
        let fov0 = 30f32.to_radians();
        if let (Some((htg, hrot, hh, hpersp)), Some((tg0, eye0)), true) = (self.home, self.ret_from, self.t >= T_END) {
            // fly back: target, orientation and framed height go over into the user's view;
            // an orthographic view is reached by narrowing the lens while backing off
            let u = ease(span(self.t, T_END, T_END + RETURN));
            let rot = look_rot(eye0, tg0).slerp(hrot, u);
            let tg = tg0.lerp(htg, u);
            let h0 = (eye0 - tg0).length() * (fov0 / 2.0).tan();
            let h = (h0.ln() + (hh.max(1e-3).ln() - h0.ln()) * u).exp();
            let fov = if hpersp { fov0 } else { fov0 + (1.5f32.to_radians() - fov0) * ease(span(u, 0.35, 1.0)) };
            let d = h / (fov / 2.0).tan();
            let eye = tg + rot * Vec3::Z * d;
            let view = Mat4::look_at_rh(eye, tg, rot * Vec3::Y);
            let proj = Mat4::perspective_rh_gl(fov, aspect, (d * 0.02).max(1.0), d + 8000.0);
            return (view, proj);
        }
        let (tg, eye) = self.cam.unwrap_or((self.head, self.head + CAM_HEAD));
        let view = Mat4::look_at_rh(eye, tg, Vec3::Y);
        let proj = Mat4::perspective_rh_gl(30f32.to_radians(), aspect, 2.0, 6000.0);
        (view, proj)
    }
    /// The rack sinks into the plate while the camera flies back (it is not there afterwards).
    fn rack_drop(&self) -> Vec3 {
        Vec3::Y * -(RACK_H + 16.0) * ease(span(self.returning(), 0.5, 1.0))
    }
    pub fn rack_now(&self) -> Vec3 {
        self.rack + self.rack_drop()
    }
    /// The nozzles to draw: the two being swapped and the rest in the rack.
    fn items(&self) -> Vec<(NozzleKind, Mat4)> {
        let p = pose(self, self.t);
        let drop = self.rack_drop();
        let place = |pos: Vec3, ang: f32| Mat4::from_translation(pos) * Mat4::from_rotation_y(ang);
        let mut items = vec![(self.to, place(p.new.0, p.new.1)), (self.from, place(p.old.0 + drop, p.old.1))];
        for k in NozzleKind::ALL {
            if k != self.to && k != self.from {
                items.push((k, place(slot_of(self.rack, k) + drop, 0.0)));
            }
        }
        items
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn span(t: f32, a: f32, b: f32) -> f32 {
    ((t - a) / (b - a)).clamp(0.0, 1.0)
}

fn bezier(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, u: f32) -> Vec3 {
    let v = 1.0 - u;
    p0 * (v * v * v) + p1 * (3.0 * v * v * u) + p2 * (3.0 * v * u * u) + p3 * (u * u * u)
}

/// Where both nozzles are at time t: (position, turn about Y in radians).
struct Pose {
    new: (Vec3, f32),
    old: (Vec3, f32),
}

fn pose(a: &NozzleAnim, t: f32) -> Pose {
    let p = pose_local(a, t);
    Pose { new: (p.new.0 + a.head, p.new.1), old: (p.old.0 + a.head, p.old.1) }
}

/// The poses with the head's nozzle tip at the origin.
fn pose_local(a: &NozzleAnim, t: f32) -> Pose {
    let tau = std::f32::consts::TAU;
    let rack = a.rack - a.head;
    let s_new = slot_of(rack, a.to);
    let s_old = slot_of(rack, a.from);
    let up_new = s_new + Vec3::Y * LIFT;
    let up_old = s_old + Vec3::Y * LIFT;
    let below = Vec3::new(0.0, -THREAD, 0.0);
    // the new nozzle
    let new = if t < T_FLY {
        let u = smooth(span(t, 0.0, T_FLY));
        (s_new.lerp(up_new, u), u * tau * 0.5)
    } else if t < T_UNSCREW {
        let u = smooth(span(t, T_FLY, T_UNSCREW));
        let p = bezier(up_new, up_new + Vec3::new(10.0, 40.0, -10.0), PARK_NEW + Vec3::new(30.0, 34.0, 18.0), PARK_NEW, u);
        (p, tau * (0.5 + 1.5 * u))
    } else if t < T_IN {
        // waits beside the head, bobbing a little
        let bob = ((t - T_UNSCREW) * 2.4).sin() * 0.8;
        (PARK_NEW + Vec3::Y * bob, tau * 2.0 + (t - T_UNSCREW) * 0.6)
    } else if t < T_SCREW {
        let u = smooth(span(t, T_IN, T_SCREW));
        let p = PARK_NEW.lerp(below, u) + Vec3::new(0.0, -5.0 * (u * std::f32::consts::PI).sin(), 0.0);
        (p, tau * 2.0 + (T_IN - T_UNSCREW) * 0.6)
    } else {
        // screwed in: TURNS turns while it rises by the thread length, slowing as it seats
        let u = span(t, T_SCREW, T_DONE);
        let e = 1.0 - (1.0 - u).powf(1.6);
        let base = tau * 2.0 + (T_IN - T_UNSCREW) * 0.6;
        (below.lerp(Vec3::ZERO, e), base + e * TURNS * tau)
    };
    // the old nozzle
    let old = if t < T_UNSCREW {
        (Vec3::ZERO, 0.0)
    } else if t < T_ASIDE {
        let u = span(t, T_UNSCREW, T_ASIDE);
        let e = u * u * (3.0 - 2.0 * u);
        (Vec3::ZERO.lerp(below, e), -e * TURNS * tau)
    } else if t < T_BACK {
        let u = smooth(span(t, T_ASIDE, T_IN));
        let p = below.lerp(PARK_OLD, u) + Vec3::new(0.0, -6.0 * (u * std::f32::consts::PI).sin(), 0.0);
        (p, -TURNS * tau)
    } else if t < T_DOWN {
        let u = smooth(span(t, T_BACK, T_DOWN));
        let p = bezier(PARK_OLD, PARK_OLD + Vec3::new(-24.0, 36.0, 20.0), up_old + Vec3::new(-6.0, 44.0, 8.0), up_old, u);
        (p, -TURNS * tau - u * tau * 1.5)
    } else {
        let u = smooth(span(t, T_DOWN, T_END - 0.6));
        (up_old.lerp(s_old, u), -TURNS * tau - tau * 1.5 - u * tau * 0.5)
    };
    Pose { new, old }
}

const CAM_RACK: Vec3 = Vec3::new(22.0, 44.0, 118.0);
const CAM_HEAD: Vec3 = Vec3::new(58.0, 14.0, 86.0);

/// Where the camera wants to be at time t: (target, eye).
fn camera_goal(a: &NozzleAnim, t: f32, p: &Pose) -> (Vec3, Vec3) {
    let (tg, eye) = camera_local(a, t, &Pose { new: (p.new.0 - a.head, p.new.1), old: (p.old.0 - a.head, p.old.1) });
    (tg + a.head, eye + a.head)
}

fn camera_local(a: &NozzleAnim, t: f32, p: &Pose) -> (Vec3, Vec3) {
    let rack = a.rack - a.head + Vec3::Y * 6.0;
    if t < T_FLY {
        let tg = rack.lerp(p.new.0, 0.55);
        (tg, tg + CAM_RACK)
    } else if t < T_UNSCREW {
        let u = smooth(span(t, T_FLY, T_UNSCREW));
        let tg = p.new.0;
        (tg, tg + CAM_RACK.lerp(CAM_HEAD, u))
    } else if t < T_BACK {
        // close to the head, slowly going round it
        let u = span(t, T_UNSCREW, T_BACK);
        let a0 = CAM_HEAD.x.atan2(CAM_HEAD.z);
        let ang = a0 - u * 0.9;
        let r = (CAM_HEAD.x * CAM_HEAD.x + CAM_HEAD.z * CAM_HEAD.z).sqrt() - 6.0 * (u * std::f32::consts::PI).sin();
        let tg = Vec3::new(0.0, 1.0, 2.0);
        (tg, tg + Vec3::new(ang.sin() * r, CAM_HEAD.y - 4.0 * u, ang.cos() * r))
    } else if t < T_DOWN {
        let u = smooth(span(t, T_BACK, T_DOWN));
        let tg = p.old.0;
        let a1 = CAM_HEAD.x.atan2(CAM_HEAD.z) - 0.9;
        let r = (CAM_HEAD.x * CAM_HEAD.x + CAM_HEAD.z * CAM_HEAD.z).sqrt();
        let from = Vec3::new(a1.sin() * r, CAM_HEAD.y - 4.0, a1.cos() * r);
        (tg, tg + from.lerp(CAM_RACK, u))
    } else {
        let tg = p.old.0.lerp(rack, 0.85);
        (tg, tg + CAM_RACK)
    }
}

fn caption(a: &NozzleAnim, t: f32) -> String {
    if t < T_UNSCREW {
        format!("{} wird aus der Ablage geholt …", a.to.name())
    } else if t < T_ASIDE {
        format!("Alte Nozzle ({}) wird herausgeschraubt …", a.from.name())
    } else if t < T_IN {
        "… und zur Seite geschoben".into()
    } else if t < T_SCREW {
        format!("{} fährt unter den Heizblock", a.to.name())
    } else if t < T_DONE {
        format!("{} wird eingeschraubt …", a.to.name())
    } else if t < T_BACK {
        "Festgezogen ✓".into()
    } else {
        format!("{} kommt zurück in die Ablage", a.from.name())
    }
}

// ---------------------------------------------------------------- geometry

/// Finish of a procedural part: sRGB colour, metallic, roughness.
type Fin = ([f32; 3], f32, f32);

const ALU: Fin = ([0.80, 0.81, 0.83], 1.0, 0.32);
const ALU_FINS: Fin = ([0.74, 0.75, 0.77], 1.0, 0.42);
const STEEL: Fin = ([0.62, 0.62, 0.64], 1.0, 0.24);
const BLACK: Fin = ([0.07, 0.07, 0.08], 0.0, 0.55);
const DARK: Fin = ([0.17, 0.18, 0.20], 0.6, 0.45);
const WIRE: Fin = ([0.72, 0.08, 0.06], 0.0, 0.45);
const RACK: Fin = ([0.14, 0.24, 0.40], 0.8, 0.36);
const HOLE: Fin = ([0.02, 0.02, 0.025], 0.0, 0.9);
const PLATE: Fin = ([0.66, 0.50, 0.24], 0.35, 0.58);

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
        self.quad(c(o, o, l), c(l, o, l), c(l, l, l), c(o, l, l), f); // +z
        self.quad(c(l, o, o), c(o, o, o), c(o, l, o), c(l, l, o), f); // -z
        self.quad(c(l, o, l), c(l, o, o), c(l, l, o), c(l, l, l), f); // +x
        self.quad(c(o, o, o), c(o, o, l), c(o, l, l), c(o, l, o), f); // -x
        self.quad(c(o, l, l), c(l, l, l), c(l, l, o), c(o, l, o), f); // +y
        self.quad(c(o, o, o), c(l, o, o), c(l, o, l), c(o, o, l), f); // -y
    }
    /// A cylinder from `base` along the unit `axis`, smooth sides, flat caps.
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

/// The print head of the scene of its own (origin: tip of the screwed-in nozzle, Y up) and the
/// bed under the rack.
fn build_head() -> Vec<f32> {
    let mut m = Mb::default();
    // heater block with cartridge, thermistor and clamp screw
    m.cube(Vec3::new(-8.0, 6.0, -7.0), Vec3::new(14.0, 16.0, 7.0), ALU);
    m.cyl(Vec3::new(9.5, 11.0, -10.5), Vec3::Z, 3.0, 21.0, 28, STEEL);
    m.cyl(Vec3::new(-4.0, 13.2, 6.5), Vec3::Z, 1.4, 1.6, 16, BLACK);
    m.cyl(Vec3::new(4.0, 12.0, 6.6), Vec3::Z, 1.7, 0.9, 16, DARK);
    for dx in [-0.9, 0.9] {
        m.cyl(Vec3::new(9.5 + dx, 11.0, 10.0), Vec3::Y, 0.55, 46.0, 8, WIRE);
    }
    // heat break and heat sink
    m.cyl(Vec3::new(0.0, 16.0, 0.0), Vec3::Y, 3.0, 7.5, 24, STEEL);
    m.cyl(Vec3::new(0.0, 23.0, 0.0), Vec3::Y, 6.5, 25.0, 32, ALU_FINS);
    for i in 0..9 {
        m.cyl(Vec3::new(0.0, 23.5 + i as f32 * 2.75, 0.0), Vec3::Y, 11.5, 1.0, 40, ALU_FINS);
    }
    // fan shroud, carriage plate and the rail it runs on
    m.cube(Vec3::new(-15.0, 18.0, -27.0), Vec3::new(15.0, 52.0, -13.0), BLACK);
    m.cube(Vec3::new(-33.0, 16.0, -35.0), Vec3::new(33.0, 68.0, -27.0), DARK);
    m.cube(Vec3::new(-22.0, 62.0, -39.0), Vec3::new(22.0, 72.0, -35.0), STEEL);
    m.cube(Vec3::new(-220.0, 64.0, -45.0), Vec3::new(220.0, 72.0, -39.0), STEEL);
    m.cube(Vec3::new(-240.0, TRAY.y - 12.0, -160.0), Vec3::new(240.0, TRAY.y - 8.0, 200.0), PLATE);
    m.0
}

/// The nozzle rack, its top centre at the origin.
fn build_rack() -> Vec<f32> {
    let mut m = Mb::default();
    let w = SLOT_GAP * 2.5 + 3.0;
    m.cube(Vec3::new(-w, -RACK_H, -10.0), Vec3::new(w, 0.0, 10.0), RACK);
    for k in NozzleKind::ALL {
        let s = slot_of(Vec3::ZERO, k);
        m.cyl(Vec3::new(s.x, 0.0, s.z), Vec3::Y, 4.4, 0.12, 24, HOLE);
    }
    m.0
}

/// A nozzle model turned from Z up (as modelled) to Y up.
fn nozzle_mesh(k: NozzleKind) -> Vec<f32> {
    let Some(mm) = model(k) else { return fallback_nozzle() };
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

/// A plain brass nozzle when the model is missing.
fn fallback_nozzle() -> Vec<f32> {
    let mut m = Mb::default();
    let brass: Fin = ([0.78, 0.60, 0.22], 1.0, 0.3);
    m.cyl(Vec3::new(0.0, 0.0, 0.0), Vec3::Y, 1.2, 2.0, 16, brass);
    m.cyl(Vec3::new(0.0, 2.0, 0.0), Vec3::Y, 3.9, 3.0, 6, brass);
    m.cyl(Vec3::new(0.0, 5.0, 0.0), Vec3::Y, 3.0, 7.5, 20, brass);
    m.0
}

// ---------------------------------------------------------------- OpenGL

const VS: &str = r#"
in vec3 a_pos; in vec3 a_nrm; in vec3 a_col; in vec3 a_mat;
uniform mat4 u_mvp; uniform mat4 u_view; uniform mat4 u_model;
out vec3 v_nrm; out vec3 v_col; out vec3 v_mat; out vec3 v_vpos;
void main() {
    vec4 wp = u_model * vec4(a_pos, 1.0);
    v_nrm = mat3(u_model) * a_nrm; v_col = a_col; v_mat = a_mat;
    v_vpos = (u_view * wp).xyz;
    gl_Position = u_mvp * wp;
}"#;

pub struct NozzleRenderer {
    prog: glow::Program,
    head: Buf,
    rack: Buf,
    nozzles: Vec<(NozzleKind, Buf)>,
}

pub struct NozzleFrame {
    pub mvp: Mat4,
    pub view: Mat4,
    /// the print head of the scene of its own (not in a printer model)
    pub head: bool,
    /// the rack's top centre
    pub rack: Option<Vec3>,
    /// nozzles to draw and where
    pub items: Vec<(NozzleKind, Mat4)>,
    /// start with a fresh depth buffer (off when drawn into the printer's picture)
    pub clear: bool,
}

impl NozzleRenderer {
    pub fn new(gl: &glow::Context) -> NozzleRenderer {
        unsafe {
            let prog = pgl::program(gl, VS, &format!("{}{}", pgl::STUDIO_GLSL, pgl::PBR_FS), &["a_pos", "a_nrm", "a_col", "a_mat"]);
            let head = pgl::float_buf(gl, &build_head(), &[3, 3, 3, 3]);
            let rack = pgl::float_buf(gl, &build_rack(), &[3, 3, 3, 3]);
            let nozzles = NozzleKind::ALL.iter().map(|k| (*k, pgl::float_buf(gl, &nozzle_mesh(*k), &[3, 3, 3, 3]))).collect();
            NozzleRenderer { prog, head, rack, nozzles }
        }
    }

    pub fn paint(&self, gl: &glow::Context, f: &NozzleFrame) {
        unsafe {
            if f.clear {
                gl.clear(glow::DEPTH_BUFFER_BIT);
            }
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
            let model = loc("u_model");
            if f.head {
                gl.uniform_matrix_4_f32_slice(model.as_ref(), false, &Mat4::IDENTITY.to_cols_array());
                gl.bind_vertex_array(Some(self.head.vao));
                gl.draw_arrays(glow::TRIANGLES, 0, self.head.count);
            }
            if let Some(r) = f.rack {
                gl.uniform_matrix_4_f32_slice(model.as_ref(), false, &Mat4::from_translation(r).to_cols_array());
                gl.bind_vertex_array(Some(self.rack.vao));
                gl.draw_arrays(glow::TRIANGLES, 0, self.rack.count);
            }
            for (k, m) in &f.items {
                if let Some((_, b)) = self.nozzles.iter().find(|(x, _)| x == k) {
                    gl.uniform_matrix_4_f32_slice(model.as_ref(), false, &m.to_cols_array());
                    gl.bind_vertex_array(Some(b.vao));
                    gl.draw_arrays(glow::TRIANGLES, 0, b.count);
                }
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
    /// Opens the nozzle picker when the filament needs another nozzle. Returns true then.
    pub fn print_nozzle_check(&mut self) -> bool {
        let s = &self.print.settings;
        if !s.nozzle_mismatch() {
            return false;
        }
        let why = format!(
            "{}: „{}“ ist abrasiv und schleift eine {}-Nozzle aus. Wähle eine verschleißfeste Nozzle.",
            NOZZLE_MISMATCH,
            s.filament.name,
            s.printer.nozzle_kind.name()
        );
        if self.print.nozzle_dlg.is_none() && self.print.nozzle_anim.is_none() {
            self.print.nozzle_dlg = Some(NozzleDlg::new(s.printer.nozzle_kind, &s.filament, Some(why)));
        }
        self.say(format!("3D-Druck: {}.", NOZZLE_MISMATCH), MsgKind::Warning);
        true
    }

    /// Opens the picker on request (button "Nozzle").
    pub fn print_nozzle_open(&mut self) {
        let s = &self.print.settings;
        let why = s.nozzle_mismatch().then(|| format!("{}: „{}“ braucht eine verschleißfeste Nozzle.", NOZZLE_MISMATCH, s.filament.name));
        self.print.nozzle_dlg = Some(NozzleDlg::new(s.printer.nozzle_kind, &s.filament, why));
    }

    /// Starts the swap: in the 3D model of the printer when there is one. With "3D-Drucker"
    /// off there is no animation: the nozzle is changed at once.
    pub fn print_nozzle_start(&mut self, from: NozzleKind, to: NozzleKind, hold: Option<f32>) {
        if !self.print.in_printer && hold.is_none() {
            self.print_nozzle_installed(to);
            return;
        }
        let mut a = NozzleAnim::new(from, to);
        a.hold = hold;
        if let Some((head, rack)) = self.print_nozzle_stage() {
            a.head = head;
            a.rack = rack;
            a.in_printer = true;
            self.print.in_printer = true;
        }
        self.print.nozzle_anim = Some(a);
    }

    pub fn print_nozzle_windows(&mut self, ctx: &egui::Context) {
        if self.print.nozzle_anim.is_some() {
            self.print_nozzle_anim(ctx);
        } else if self.print.nozzle_dlg.is_some() {
            self.print_nozzle_dialog(ctx);
        }
    }

    fn print_nozzle_dialog(&mut self, ctx: &egui::Context) {
        let cur = self.print.settings.printer.nozzle_kind;
        let fil = self.print.settings.filament.clone();
        let Some(dlg) = self.print.nozzle_dlg.as_mut() else { return };
        if dlg.tex.is_empty() {
            for k in NozzleKind::ALL {
                if let Some(img) = picture(k) {
                    dlg.tex.push((k, ctx.load_texture(format!("nozzle_{}", k.asset()), img, egui::TextureOptions::LINEAR)));
                }
            }
        }
        let mut install = None;
        let mut close = false;
        // dim everything behind it
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("nozzle_dim")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
            let (_, r) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(110));
            if r.clicked() {
                close = true;
            }
        });
        let card_w = 158.0;
        let width = card_w * 5.0 + 4.0 * 12.0 + 40.0;
        egui::Area::new(egui::Id::new("nozzle_dlg")).order(egui::Order::Foreground).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            egui::Frame::new().fill(Color32::from_rgb(248, 249, 251)).stroke(Stroke::new(1.0_f32, Color32::from_rgb(170, 176, 186))).corner_radius(8.0).inner_margin(20.0).shadow(egui::epaint::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(90) }).show(ui, |ui| {
                ui.set_width(width - 40.0);
                ui.label(egui::RichText::new("Nozzle wählen").size(20.0).strong().color(Color32::from_rgb(30, 36, 44)));
                ui.label(egui::RichText::new(format!("Filament: {}   ·   eingebaut: {}", fil.name, cur.name())).size(13.0).color(Color32::from_rgb(96, 102, 112)));
                if let Some(w) = &dlg.why {
                    ui.add_space(8.0);
                    egui::Frame::new().fill(Color32::from_rgb(253, 234, 232)).stroke(Stroke::new(1.0_f32, Color32::from_rgb(222, 120, 110))).corner_radius(5.0).inner_margin(10.0).show(ui, |ui| {
                        ui.set_width(width - 62.0);
                        ui.label(egui::RichText::new(format!("⚠ {}", w)).size(13.5).color(Color32::from_rgb(160, 32, 24)));
                    });
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for k in NozzleKind::ALL {
                        let (r, resp) = ui.allocate_exact_size(vec2(card_w, 318.0), Sense::click());
                        let fits = k.fits(&fil);
                        let sel = dlg.sel == k;
                        let hover = resp.hovered();
                        let p = ui.painter();
                        let bg = if sel { Color32::from_rgb(226, 238, 252) } else if hover { Color32::from_rgb(240, 244, 249) } else { Color32::WHITE };
                        p.rect_filled(r, 7.0, bg);
                        let border = if sel { Stroke::new(2.5_f32, Color32::from_rgb(30, 120, 220)) } else { Stroke::new(1.0_f32, Color32::from_rgb(200, 205, 212)) };
                        p.rect_stroke(r, 7.0, border, StrokeKind::Inside);
                        let img_r = Rect::from_min_size(r.min + vec2(14.0, 10.0), vec2(card_w - 28.0, (card_w - 28.0) * 620.0 / 400.0));
                        if let Some((_, t)) = dlg.tex.iter().find(|(x, _)| *x == k) {
                            p.image(t.id(), img_r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), if fits { Color32::WHITE } else { Color32::from_gray(200) });
                        } else {
                            p.rect_filled(img_r, 4.0, Color32::from_rgb(40, 42, 46));
                        }
                        let ty = img_r.bottom() + 8.0;
                        p.text(pos2(r.center().x, ty), Align2::CENTER_TOP, short_name(k), FontId::proportional(14.0), Color32::from_rgb(30, 36, 44));
                        let (tag, col) = if k == cur {
                            ("● eingebaut", Color32::from_rgb(90, 96, 106))
                        } else if !fits {
                            ("✕ nicht geeignet", Color32::from_rgb(190, 40, 30))
                        } else if k == recommended(&fil) {
                            ("★ empfohlen", Color32::from_rgb(20, 140, 60))
                        } else {
                            ("✓ geeignet", Color32::from_rgb(40, 130, 70))
                        };
                        p.text(pos2(r.center().x, ty + 20.0), Align2::CENTER_TOP, tag, FontId::proportional(12.5), col);
                        if k == cur && !fits {
                            p.text(pos2(r.center().x, ty + 36.0), Align2::CENTER_TOP, "✕ nicht geeignet", FontId::proportional(12.0), Color32::from_rgb(190, 40, 30));
                        }
                        if resp.clicked() {
                            dlg.sel = k;
                        }
                        if resp.double_clicked() && k != cur {
                            install = Some(k);
                        }
                    }
                });
                ui.add_space(10.0);
                ui.label(egui::RichText::new(dlg.sel.name()).size(14.0).strong().color(Color32::from_rgb(30, 36, 44)));
                ui.label(egui::RichText::new(dlg.sel.about()).size(13.0).color(Color32::from_rgb(70, 76, 86)));
                if !dlg.sel.fits(&fil) {
                    ui.label(egui::RichText::new(format!("{} – mit dieser Nozzle kann nicht gesliced werden.", NOZZLE_MISMATCH)).size(13.0).color(Color32::from_rgb(190, 40, 30)));
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let can = dlg.sel != cur;
                        let label = if can { format!("{} einbauen", short_name(dlg.sel)) } else { "Ist schon eingebaut".to_string() };
                        if ui.add_enabled(can, egui::Button::new(egui::RichText::new(label).size(14.0).color(if can { Color32::WHITE } else { Color32::GRAY })).fill(Color32::from_rgb(30, 120, 220)).min_size(vec2(170.0, 32.0))).clicked() {
                            install = Some(dlg.sel);
                        }
                        if ui.add(egui::Button::new(egui::RichText::new("Abbrechen").size(14.0)).min_size(vec2(110.0, 32.0))).clicked() {
                            close = true;
                        }
                    });
                });
            });
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if let Some(k) = install {
            self.print.nozzle_dlg = None;
            self.print_nozzle_start(cur, k, None);
        } else if close {
            self.print.nozzle_dlg = None;
        }
    }

    /// The swap in a scene of its own: only for printers without a 3D model.
    fn print_nozzle_anim(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let Some(a) = self.print.nozzle_anim.as_mut() else { return };
        if a.in_printer {
            return;
        }
        a.step(now);
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("nozzle_dim")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
            let _ = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(140));
        });
        let size = vec2((screen.width() * 0.86).min(1180.0), (screen.height() * 0.84).min(720.0));
        let gpu = self.print.nozzle_gpu.clone();
        let has_gl = self.renderer.is_some();
        let mut skip = false;
        egui::Area::new(egui::Id::new("nozzle_anim")).order(egui::Order::Foreground).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::click());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect.expand(1.0), 10.0, Color32::from_rgb(20, 22, 26));
            super::dlgkit::gradient(&painter, rect, Color32::from_rgb(64, 70, 80), Color32::from_rgb(22, 24, 28));
            let (view, proj) = a.matrices(rect.width() / rect.height());
            let mvp = proj * view;
            if has_gl {
                let frame = Arc::new(NozzleFrame { mvp, view, head: true, rack: Some(a.rack), items: a.items(), clear: true });
                paint(&painter, rect, gpu, frame);
            }
            skip = overlay(ui, &painter, rect, a, mvp);
        });
        self.print_nozzle_after(ctx, skip);
    }

    /// Ends the swap when it is over or skipped: the new nozzle is in.
    fn print_nozzle_after(&mut self, ctx: &egui::Context, mut skip: bool) {
        let Some(a) = self.print.nozzle_anim.as_ref() else { return };
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            skip = true;
        }
        if a.hold.is_some() && !skip {
            return;
        }
        // skipped while the swap runs: straight into the flight back to the user's view
        if skip && a.home.is_some() && a.t < T_END {
            let now = ctx.input(|i| i.time);
            if let Some(a) = self.print.nozzle_anim.as_mut() {
                a.start = Some(now - T_END as f64);
                a.ret_from = None;
                a.hold = None;
            }
            ctx.request_repaint();
            return;
        }
        if !(skip || a.finished()) {
            ctx.request_repaint();
            return;
        }
        let to = a.to;
        self.print.nozzle_anim = None;
        self.print_nozzle_installed(to);
    }

    /// The nozzle `to` is in the printer: stores it and says whether it suits the filament.
    fn print_nozzle_installed(&mut self, to: NozzleKind) {
        self.print.settings.printer.nozzle_kind = to;
        let f = &self.print.settings.filament;
        if to.fits(f) {
            self.say(format!("3D-Druck: {} eingebaut – passt zu {}.", to.name(), f.name), MsgKind::Success);
        } else {
            self.say(format!("3D-Druck: {} eingebaut. {}.", to.name(), NOZZLE_MISMATCH), MsgKind::Warning);
        }
    }

    /// Where the swap happens in the printer's 3D model: (nozzle tip, rack) in world
    /// coordinates; None when the printer has no model.
    pub(super) fn print_nozzle_stage(&self) -> Option<(Vec3, Vec3)> {
        let p = &self.print.settings.printer;
        let m = print_models::printer_model(&p.vendor, &p.model).and_then(|f| print_models::load(&f).ok())?;
        let tip = m.nozzle_tip()?;
        let (bx, by) = p.bed_size();
        // printer frame (Z up, origin front left of the bed) → world (Y up)
        let world = |x: f64, y: f64, z: f64| Vec3::new(x as f32, z as f32, -y as f32);
        let head = world(tip[0] + bx / 2.0, tip[1] + by / 2.0, tip[2]);
        // the rack stands on the plate near its front edge, left of the middle
        let rack = world((bx / 2.0 - 30.0).max(SLOT_GAP as f64 * 3.0), 16.0, RACK_H as f64);
        Some((head, rack))
    }

    /// What the print viewport draws of the nozzle into the printer model: the installed one
    /// at the print head, or the swap with its own camera. Returns (view, projection) to use
    /// instead of the viewport camera while the swap runs, and the frame to paint.
    pub(super) fn print_nozzle_view(&mut self, now: f64, aspect: f32, view: Mat4, proj: Mat4) -> Option<(Mat4, Mat4, Arc<NozzleFrame>, bool)> {
        if !self.print.in_printer {
            return None;
        }
        let (head, _) = self.print_nozzle_stage()?;
        let c = self.camera;
        let home = (c.target.as_vec3(), c.rot.as_quat().normalize(), c.scale as f32, c.perspective);
        if let Some(a) = self.print.nozzle_anim.as_mut().filter(|a| a.in_printer) {
            a.head = head;
            a.home = Some(home);
            a.step(now);
            let (v, p) = a.matrices(aspect);
            let frame = NozzleFrame { mvp: p * v, view: v, head: false, rack: Some(a.rack_now()), items: a.items(), clear: false };
            return Some((v, p, Arc::new(frame), true));
        }
        let k = self.print.settings.printer.nozzle_kind;
        let frame = NozzleFrame { mvp: proj * view, view, head: false, rack: None, items: vec![(k, Mat4::from_translation(head))], clear: false };
        Some((view, proj, Arc::new(frame), false))
    }

    /// Paints the nozzle frame into the viewport and, while the swap runs, its caption.
    pub(super) fn print_nozzle_paint(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, rect: Rect, frame: Arc<NozzleFrame>, anim: bool) {
        let mvp = frame.mvp;
        paint(painter, rect, self.print.nozzle_gpu.clone(), frame);
        if !anim {
            return;
        }
        let skip = match self.print.nozzle_anim.as_ref() {
            Some(a) => overlay(ui, painter, rect, a, mvp),
            None => false,
        };
        let ctx = ui.ctx().clone();
        self.print_nozzle_after(&ctx, skip);
    }
}

fn paint(painter: &egui::Painter, rect: Rect, gpu: Arc<Mutex<Option<NozzleRenderer>>>, frame: Arc<NozzleFrame>) {
    let cb = eframe::egui_glow::CallbackFn::new(move |_info, pp| {
        if let Ok(mut g) = gpu.lock() {
            let r = g.get_or_insert_with(|| NozzleRenderer::new(pp.gl()));
            r.paint(pp.gl(), &frame);
        }
    });
    painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
}

/// Rack labels, caption, progress and the skip button; true when skipped.
fn overlay(ui: &mut egui::Ui, painter: &egui::Painter, rect: Rect, a: &NozzleAnim, mvp: Mat4) -> bool {
    let t = a.t;
    // fades out while the camera flies back
    let fade = 1.0 - ease(a.returning() * 2.5);
    if fade <= 0.0 {
        return false;
    }
    let mut painter = painter.clone();
    painter.multiply_opacity(fade);
    let painter = &painter;
    let (from, to) = (a.from, a.to);
    let project = |w: Vec3| {
        let c = mvp * w.extend(1.0);
        (c.w > 0.1).then(|| pos2(rect.min.x + (c.x / c.w * 0.5 + 0.5) * rect.width(), rect.min.y + (0.5 - c.y / c.w * 0.5) * rect.height()))
    };
    for k in NozzleKind::ALL {
        let s = slot_of(a.rack, k);
        if let Some(sp) = project(Vec3::new(s.x, a.rack.y - RACK_H, a.rack.z + 10.0)) {
            if rect.contains(sp) {
                let col = if k == to { Color32::from_rgb(120, 200, 255) } else if k == from { Color32::from_rgb(255, 200, 120) } else { Color32::from_rgb(230, 232, 236) };
                let g = painter.layout_no_wrap(short_name(k).to_string(), FontId::proportional(12.0), col);
                let r = Rect::from_center_size(sp + vec2(0.0, 6.0 + g.size().y / 2.0), g.size() + vec2(8.0, 2.0));
                painter.rect_filled(r, 3.0, Color32::from_black_alpha(120));
                painter.galley(r.min + vec2(4.0, 1.0), g, col);
            }
        }
    }
    let bar = Rect::from_min_size(pos2(rect.min.x, rect.max.y - 58.0), vec2(rect.width(), 58.0));
    painter.rect_filled(bar, 0.0, Color32::from_black_alpha(140));
    painter.text(pos2(bar.min.x + 20.0, bar.center().y - 6.0), Align2::LEFT_CENTER, caption(a, t), FontId::proportional(17.0), Color32::WHITE);
    let pr = Rect::from_min_size(pos2(bar.min.x + 20.0, bar.max.y - 14.0), vec2(rect.width() - 180.0, 4.0));
    painter.rect_filled(pr, 2.0, Color32::from_white_alpha(40));
    painter.rect_filled(Rect::from_min_size(pr.min, vec2(pr.width() * (t / T_END).clamp(0.0, 1.0), 4.0)), 2.0, Color32::from_rgb(60, 150, 240));
    let head = Rect::from_min_size(rect.min + vec2(12.0, 10.0), vec2(330.0, 56.0));
    painter.rect_filled(head, 6.0, Color32::from_black_alpha(120));
    painter.text(head.min + vec2(10.0, 6.0), Align2::LEFT_TOP, "Nozzle-Wechsel", FontId::proportional(20.0), Color32::WHITE);
    painter.text(head.min + vec2(10.0, 32.0), Align2::LEFT_TOP, format!("{}  →  {}", from.name(), to.name()), FontId::proportional(13.0), Color32::from_rgb(210, 214, 222));
    let sb = Rect::from_min_size(pos2(bar.max.x - 140.0, bar.center().y - 16.0), vec2(120.0, 32.0));
    let r = ui.interact(sb, egui::Id::new("nozzle_skip"), if fade > 0.5 { Sense::click() } else { Sense::hover() });
    painter.rect_filled(sb, 6.0, if r.hovered() { Color32::from_white_alpha(70) } else { Color32::from_white_alpha(36) });
    painter.text(sb.center(), Align2::CENTER_CENTER, if t < T_END { "Überspringen" } else { "Fertig" }, FontId::proportional(14.0), Color32::WHITE);
    r.clicked()
}

fn short_name(k: NozzleKind) -> &'static str {
    match k {
        NozzleKind::Brass => "Messing",
        NozzleKind::HardenedSteel => "Gehärteter Stahl",
        NozzleKind::RubyTip => "Rubin-Spitze",
        NozzleKind::ZodiacCrb => "Zodiac CRB",
        NozzleKind::ZodiacPro => "Zodiac PRO",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_and_new_meet_at_the_head() {
        let mut a = NozzleAnim::new(NozzleKind::Brass, NozzleKind::RubyTip);
        // somewhere in a printer
        a.head = Vec3::new(160.0, 170.0, -120.0);
        a.rack = Vec3::new(100.0, 8.0, -16.0);
        // start: new one in its slot, old one screwed in
        let p = pose(&a, 0.0);
        assert!(p.new.0.distance(slot_of(a.rack, NozzleKind::RubyTip)) < 1e-3);
        assert!(p.old.0.distance(a.head) < 1e-3);
        // end: new one screwed in, old one back in its slot
        let p = pose(&a, T_END);
        assert!(p.new.0.distance(a.head) < 1e-3);
        assert!(p.old.0.distance(slot_of(a.rack, NozzleKind::Brass)) < 1e-3);
        // never inside each other
        let mut t = 0.0;
        while t < T_END {
            let p = pose(&a, t);
            assert!(p.new.0.distance(p.old.0) > 7.0, "t = {}", t);
            t += 0.05;
        }
    }

    #[test]
    fn nozzle_models_load() {
        for k in NozzleKind::ALL {
            if print_models::assets_root().is_some_and(|r| r.join("Nozzles/Models").is_dir()) {
                assert!(model(k).is_some_and(|m| m.opaque.len() > print_models::STRIDE * 3000), "{:?}", k);
                assert!(picture(k).is_some(), "{:?}", k);
            }
        }
    }
}
