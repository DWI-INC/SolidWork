//! Where the user's keys and buttons meet the application: the raw input of every frame goes
//! through the key map, and the commands no tool listens for itself are carried out here.

use super::camera::StdView;
use super::keymap::{self, place, Act, Situation};
use super::pcb::PcbView;
use super::settings::SetPage;
use super::sketcher::Tool as Sk;
use super::*;
use eframe::egui::{self, Event, ViewportCommand};

/// The command that starts this feature, for the key in its tip.
pub fn act_of(k: &FeatureKind) -> Option<Act> {
    Some(match k {
        FeatureKind::Sketch(_) => Act::Sketch,
        FeatureKind::Extrude(_) => Act::Extrude,
        FeatureKind::Revolve(_) => Act::Revolve,
        FeatureKind::Sweep(_) => Act::Sweep,
        FeatureKind::Hole(_) => Act::Hole,
        FeatureKind::Round(_) => Act::Round,
        FeatureKind::Chamfer(_) => Act::Chamfer,
        FeatureKind::Shell(_) => Act::Shell,
        FeatureKind::Draft(_) => Act::Draft,
        FeatureKind::DatumPlane(_) => Act::Plane,
        FeatureKind::DatumAxis(_) => Act::Axis,
        FeatureKind::DatumCsys(_) => Act::Csys,
        _ => return None,
    })
}

/// The key of a sketch tool for menus, "" when it has none.
pub fn tool_hint(ctx: &egui::Context, t: Sk) -> String {
    let a = match t {
        Sk::Select => Act::SkSelect,
        Sk::Line => Act::SkLine,
        Sk::Rect => Act::SkRect,
        Sk::Circle => Act::SkCircle,
        Sk::Arc3 => Act::SkArc,
        Sk::Spline => Act::SkSpline,
        Sk::Point => Act::SkPoint,
        Sk::Centerline => Act::SkCenterline,
        Sk::Fillet => Act::SkFillet,
        Sk::Trim => Act::SkTrim,
        Sk::Mirror => Act::SkMirror,
        Sk::Dimension => Act::SkDimension,
        Sk::Ellipse => Act::SkEllipse,
        Sk::Polygon => Act::SkPolygon,
        Sk::Chamfer => Act::SkChamfer,
        Sk::Offset => Act::SkOffset,
        _ => return String::new(),
    };
    navinput::hint(ctx, a)
}

/// The name of a sketch tool with its key: "Spline (S)".
pub fn tool_tip(ctx: &egui::Context, text: &str, t: Sk) -> String {
    match tool_hint(ctx, t) {
        h if h.is_empty() => text.to_string(),
        h => format!("{text} ({h})"),
    }
}

impl App {
    /// Which tool the keys belong to now.
    fn key_place(&self) -> u16 {
        if self.page_open() {
            place::PAGE
        } else if self.creo.home {
            place::HOME
        } else if self.drawing_active() {
            place::DRAWING
        } else if self.tab == Tab::Pcb {
            match self.pcb.view {
                PcbView::Schematic => place::SCHEMATIC,
                PcbView::Board => place::BOARD,
                PcbView::Breadboard => place::BREADBOARD,
            }
        } else if self.tab == Tab::Draft2d {
            place::DRAFT
        } else if self.sketch.is_some() {
            place::SKETCH
        } else if self.tab == Tab::Print {
            place::PRINT
        } else if self.tab == Tab::Cnc {
            place::CNC
        } else if self.editor.is_some() {
            place::FEATURE
        } else {
            place::MODEL
        }
    }

    /// Runs before egui reads the events of a frame.
    pub fn input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let inp = &mut self.input;
        if inp.published.as_deref() != Some(&inp.prefs) {
            let p = Arc::new(inp.prefs.clone());
            navinput::publish(ctx, p.clone());
            inp.published = Some(p);
        }
        navinput::prepare(ctx, raw, &inp.prefs.nav);
        if self.creo.hm.settings != Some(SetPage::Keys) {
            inp.capture = None;
        }
        if inp.capture.is_some() {
            if let Some(ch) = keymap::pressed(&raw.events) {
                inp.captured(ch);
            }
            raw.events.retain(|e| !matches!(e, Event::Key { .. } | Event::Text(_) | Event::Cut | Event::Copy | Event::Paste(_)));
            return;
        }
        // a question takes the whole keyboard
        if self.close_ask.is_some() || !self.questions.is_empty() {
            return;
        }
        let focus = ctx.wants_keyboard_input();
        // the command line of the 2D-Konstruktion listens all the time, without being typed into
        let line = self.tab == Tab::Draft2d && self.d2.cmdline.is_empty() && ctx.memory(|m| m.has_focus(egui::Id::new("d2_cmdline")));
        let at = Situation { place: self.key_place(), focus, typing: focus && !line };
        let opt = self.input.prefs.options();
        self.input.prefs.keys.translate(raw, at, &opt, &mut self.input.held, &mut self.input.queue);
        for a in navinput::take_asked(ctx) {
            self.input.prefs.keys.ask(a, at, raw, &mut self.input.queue);
        }
    }

    /// Carries out what `input_hook` queued.
    pub(super) fn run_acts(&mut self, ctx: &egui::Context) {
        for a in std::mem::take(&mut self.input.queue) {
            self.run_command(ctx, a);
        }
    }

    /// A dialog is open that takes the keys of the model.
    fn keys_taken(&self) -> bool {
        self.loop_offer.is_some()
            || self.creo.open.is_some()
            || self.creo.export.is_some()
            || self.creo.name_dialog.is_some()
            || self.creo.browser.is_some()
            || self.creo.suppress.is_some()
    }

    pub fn run_command(&mut self, ctx: &egui::Context, a: Act) {
        use Act::*;
        // the view behind a file window stays as it is
        if a.def().group == "Ansicht" && self.keys_taken() {
            return;
        }
        let step = self.input.prefs.nav.clone();
        let (w, h) = self.viewport_size;
        // the drag that turns the view by the set angle (see Camera::orbit)
        let turn = step.key_turn.to_radians() / 0.008;
        let by = step.key_move / 100.0 * h;
        let zoom = f64::from(1.0 + step.key_zoom / 100.0);
        match a {
            FullScreen => {
                let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!on));
            }
            Settings => match self.creo.hm.settings {
                Some(_) => self.creo.hm.settings = None,
                None => self.open_settings(None),
            },
            Messages => self.windows.messages = !self.windows.messages,
            Slicer if !self.keys_taken() => self.print_open(),
            MachineCams => self.cams_toggle(),
            UiBigger => egui::gui_zoom::zoom_in(ctx),
            UiSmaller => egui::gui_zoom::zoom_out(ctx),
            UiReset => ctx.set_zoom_factor(1.0),
            CollabSide => self.collab_toggle(),
            CollabMic => self.collab_mic(),
            Search => self.creo.search = Some(String::new()),
            // ⌃V standing for ⌘V: only the window layer can read the clipboard
            SkPaste => ctx.send_viewport_cmd(ViewportCommand::RequestPaste),

            ViewFront => self.key_view(StdView::Front),
            ViewBack => self.key_view(StdView::Back),
            ViewLeft => self.key_view(StdView::Left),
            ViewRight => self.key_view(StdView::Right),
            ViewTop => self.key_view(StdView::Top),
            ViewBottom => self.key_view(StdView::Bottom),
            ZoomIn => self.camera.zoom_at(1.0 / zoom, (w / 2.0, h / 2.0), (w, h)),
            ZoomOut => self.camera.zoom_at(zoom, (w / 2.0, h / 2.0), (w, h)),
            TurnLeft => self.key_turn(-turn, 0.0),
            TurnRight => self.key_turn(turn, 0.0),
            TurnUp => self.key_turn(0.0, -turn),
            TurnDown => self.key_turn(0.0, turn),
            MoveLeft => self.camera.pan(-by, 0.0, h),
            MoveRight => self.camera.pan(by, 0.0, h),
            MoveUp => self.camera.pan(0.0, -by, h),
            MoveDown => self.camera.pan(0.0, by, h),
            Perspective => self.camera.perspective = !self.camera.perspective,

            ShowPlanes => self.show_planes = !self.show_planes,
            ShowAxes => self.show_axes = !self.show_axes,
            ShowPoints => self.show_points = !self.show_points,
            ShowCsys => self.show_csys = !self.show_csys,
            ShowSpin => self.show_spin = !self.show_spin,
            ShowNav => self.show_nav = !self.show_nav,
            ShowRibbon => {
                self.creo.ribbon_min = !self.creo.ribbon_min;
                self.creo.peek = false;
            }

            SkSelect => self.key_sketch(Sk::Select),
            SkCircle => self.key_sketch(Sk::Circle),
            SkArc => self.key_sketch(Sk::Arc3),
            SkSpline => self.key_sketch(Sk::Spline),
            SkPoint => self.key_sketch(Sk::Point),
            SkCenterline => self.key_sketch(Sk::Centerline),
            SkFillet => self.key_sketch(Sk::Fillet),
            SkTrim => self.key_sketch(Sk::Trim),
            SkMirror => self.key_sketch(Sk::Mirror),
            SkDimension => self.key_sketch(Sk::Dimension),
            SkEllipse => self.key_sketch(Sk::Ellipse),
            SkPolygon => self.key_sketch(Sk::Polygon),
            SkChamfer => self.key_sketch(Sk::Chamfer),
            SkOffset => self.key_sketch(Sk::Offset),

            Revolve => self.key_feature(FeatureKind::new_revolve(), false),
            Sweep => self.key_feature(FeatureKind::new_sweep(), false),
            Blend => self.key_feature(FeatureKind::new_blend(), false),
            Pattern => self.key_feature(FeatureKind::new_pattern(), false),
            Mirror => self.key_feature(FeatureKind::new_mirror(), false),
            Plane => self.key_feature(FeatureKind::new_plane(), false),
            Axis => self.key_feature(FeatureKind::new_axis(), false),
            Csys => self.key_feature(FeatureKind::new_csys(), false),
            Hole => self.key_feature(FeatureKind::new_hole(), true),
            Chamfer => self.key_feature(FeatureKind::new_chamfer(), true),
            Shell => self.key_feature(FeatureKind::new_shell(), true),
            Draft => self.key_feature(FeatureKind::new_draft(), true),
            Rib => self.key_feature(FeatureKind::new_rib(), true),
            InSketch | InValue | InFlip | InRemove | InThin | InSurface | InDepth | InSymmetric | InThrough | InAxis | InTurn90 | InTurn180 | InTurn360 | InPreview => {
                if !self.keys_taken() {
                    self.feature_switch(ctx, a);
                }
            }
            // the tools listen for these themselves
            _ => {}
        }
        ctx.request_repaint();
    }

    fn key_view(&mut self, v: StdView) {
        self.camera.rot = v.rotation();
        self.fit_pending = true;
    }

    fn key_turn(&mut self, dx: f32, dy: f32) {
        if self.input.prefs.nav.upright {
            self.camera.orbit_upright(dx, dy);
        } else {
            self.camera.orbit(dx, dy);
        }
    }

    fn key_sketch(&mut self, t: Sk) {
        if let Some(s) = &mut self.sketch {
            s.set_tool(t);
        }
    }

    /// Starts a feature under the same conditions as R, X and S (see `shortcuts`).
    fn key_feature(&mut self, k: FeatureKind, solid: bool) {
        if self.keys_taken() || self.editor.is_some() || self.in_asm() || self.sketch.is_some() || self.placing() {
            return;
        }
        // these tools show the model but do not build it; an open question comes first
        let other = matches!(self.tab, Tab::LiveSim | Tab::Mould | Tab::Flex | Tab::Mech | Tab::Weld | Tab::Htl);
        if other || self.file_menu || self.delete_ask.is_some() || self.new_dialog.is_some() {
            return;
        }
        if solid && self.result.topo.polys.is_empty() {
            self.say("Dafür braucht das Teil zuerst einen Volumenkörper.", MsgKind::Warning);
            return;
        }
        self.mini = None;
        self.start_feature(k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Key, Modifiers, RawInput};

    fn press(app: &mut App, ctx: &egui::Context, key: Key, modifiers: Modifiers) -> RawInput {
        let mut raw = RawInput { events: vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }], modifiers, focused: true, ..Default::default() };
        app.input_hook(ctx, &mut raw);
        app.run_acts(ctx);
        raw.events.push(Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers });
        app.input.held = Default::default();
        raw
    }

    fn model() -> App {
        let mut app = App::new(None);
        app.creo.home = false;
        app.tab = Tab::Model;
        app
    }

    #[test]
    fn view_keys_move_the_camera() {
        let (mut app, ctx) = (model(), egui::Context::default());
        let start = app.camera;
        press(&mut app, &ctx, Key::ArrowLeft, Modifiers::NONE);
        assert!(app.camera.rot.angle_between(start.rot).to_degrees() > 10.0);
        press(&mut app, &ctx, Key::ArrowRight, Modifiers::NONE);
        assert!(app.camera.rot.angle_between(start.rot) < 1e-3);
        press(&mut app, &ctx, Key::Plus, Modifiers::NONE);
        assert!((app.camera.scale - start.scale / 1.2).abs() < 1e-4);
        press(&mut app, &ctx, Key::Num5, Modifiers::COMMAND | Modifiers::ALT);
        assert_eq!(app.camera.rot, StdView::Top.rotation());
    }

    #[test]
    fn features_get_keys_of_their_own() {
        let (mut app, ctx) = (model(), egui::Context::default());
        app.input.prefs.keys.assign(Act::Revolve, 0, keymap::pressed(&[Event::Key { key: Key::D, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]));
        press(&mut app, &ctx, Key::D, Modifiers::NONE);
        assert!(matches!(app.editor.as_ref().map(|e| &e.feature.kind), Some(FeatureKind::Revolve(_))) || app.sketch.is_some());
    }

    #[test]
    fn features_start_with_their_default_keys() {
        use FeatureKind as F;
        let part = || {
            let mut app = model();
            app.data = demo::bracket();
            app.regenerate(false);
            app
        };
        let ctx = egui::Context::default();
        let keys: [(Key, FeatureKind); 13] = [
            (Key::D, F::new_revolve()),
            (Key::Z, F::new_sweep()),
            (Key::V, F::new_blend()),
            (Key::B, F::new_hole()),
            (Key::F, F::new_chamfer()),
            (Key::H, F::new_shell()),
            (Key::N, F::new_draft()),
            (Key::L, F::new_rib()),
            (Key::M, F::new_pattern()),
            (Key::G, F::new_mirror()),
            (Key::E, F::new_plane()),
            (Key::A, F::new_axis()),
            (Key::K, F::new_csys()),
        ];
        for (key, kind) in &keys {
            let mut app = part();
            press(&mut app, &ctx, *key, Modifiers::NONE);
            let got = app.editor.as_ref().map(|e| std::mem::discriminant(&e.feature.kind));
            assert_eq!(got, Some(std::mem::discriminant(kind)), "{key:?}");
        }
        // ⇧D is no command, and tools that only show the model start nothing
        let mut app = part();
        press(&mut app, &ctx, Key::D, Modifiers::SHIFT);
        for t in [Tab::LiveSim, Tab::Mould, Tab::Flex, Tab::Print, Tab::Cnc] {
            app.tab = t;
            press(&mut app, &ctx, Key::D, Modifiers::NONE);
            assert!(app.editor.is_none(), "{t:?}");
        }
        // without a solid a hole says what is missing
        let mut app = model();
        press(&mut app, &ctx, Key::B, Modifiers::NONE);
        assert!(app.editor.is_none() && app.messages.last().unwrap().text.contains("Volumenkörper"));
    }

    /// As in AutoCAD: K a circle, L a line … while a sketch is open. L and R are read by the
    /// sketcher itself and reach it unchanged.
    #[test]
    fn sketch_tools_start_with_their_letter() {
        let (mut app, ctx) = (model(), egui::Context::default());
        app.handle_pick(Some(Pick::Plane(TOP_ID)), false);
        app.start_feature(FeatureKind::new_extrude());
        assert!(app.sketch.is_some());
        let keys = [
            (Key::K, Sk::Circle),
            (Key::B, Sk::Arc3),
            (Key::S, Sk::Spline),
            (Key::P, Sk::Point),
            (Key::M, Sk::Centerline),
            (Key::V, Sk::Fillet),
            (Key::T, Sk::Trim),
            (Key::D, Sk::Dimension),
            (Key::E, Sk::Ellipse),
            (Key::N, Sk::Polygon),
            (Key::F, Sk::Chamfer),
            (Key::O, Sk::Offset),
            (Key::C, Sk::Circle),
            (Key::A, Sk::Select),
        ];
        for (key, tool) in keys {
            press(&mut app, &ctx, key, Modifiers::NONE);
            assert!(app.sketch.as_ref().is_some_and(|s| s.tool == tool), "{key:?}");
        }
        for key in [Key::L, Key::R] {
            let raw = press(&mut app, &ctx, key, Modifiers::NONE);
            assert!(raw.events.iter().any(|e| matches!(e, Event::Key { key: k, pressed: true, .. } if *k == key)), "{key:?}");
        }
        assert!(app.sketch.is_some(), "a feature key ended the sketch");
    }

    #[test]
    fn a_new_combination_is_asked_for() {
        let (mut app, ctx) = (model(), egui::Context::default());
        app.open_settings(Some(SetPage::Keys));
        app.input.capture = Some((Act::Round, 0));
        // taken by another command: the page asks first, nothing reaches the model
        assert!(press(&mut app, &ctx, Key::X, Modifiers::NONE).events.len() == 1);
        assert!(app.input.clash.is_some() && app.editor.is_none());
        assert_eq!(app.input.prefs.keys.hint(Act::Round), "R");
        app.input.settle(true);
        assert_eq!((app.input.prefs.keys.hint(Act::Round).as_str(), app.input.prefs.keys.keys(Act::Extrude).len()), ("X", 0));
        // free: taken at once. Esc gives up
        app.input.capture = Some((Act::Extrude, 0));
        press(&mut app, &ctx, Key::Escape, Modifiers::NONE);
        assert!(app.input.capture.is_none() && app.input.prefs.keys.keys(Act::Extrude).is_empty());
        app.input.capture = Some((Act::Extrude, 0));
        press(&mut app, &ctx, Key::P, Modifiers::NONE);
        assert_eq!(app.input.prefs.keys.hint(Act::Extrude), "P");
    }

    #[test]
    fn settings_are_kept() {
        let mut app = model();
        app.input.prefs.nav.orbit_speed = 1.5;
        let json = serde_json::to_string(&app.input.prefs).unwrap();
        assert_eq!(navinput::InputPrefs::from_json(&json).unwrap(), app.input.prefs);
    }
}
