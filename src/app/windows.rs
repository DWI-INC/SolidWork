//! Several windows, and the question before one closes.
//!
//! Every window is a SolidWork program of its own (like Creo's sessions): a long regeneration,
//! slicing or a crash in one never touches the others. The first window starts another with
//! `solidwork --new-window [--new <kind> --name <name> …] [file]`.

use super::assembly::{NewKind, NewSource, NewSpec};
use super::*;
use std::ffi::OsString;

/// What the command line asks for.
#[derive(Default, Debug, PartialEq)]
pub struct Launch {
    /// opened from another window
    pub extra: bool,
    /// left, top, width and height of the window
    pub place: Option<[f32; 4]>,
    pub new: Option<NewSpec>,
    pub file: Option<PathBuf>,
}

impl Launch {
    /// `args` without the program name. Unknown options are ignored.
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Launch {
        let mut l = Launch::default();
        let mut spec = NewSpec::default();
        let mut kind = None;
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            match a.to_str() {
                Some("--new-window") => l.extra = true,
                Some("--place") => {
                    let v: Vec<f32> = it.next().and_then(|s| s.into_string().ok()).unwrap_or_default().split(',').filter_map(|x| x.parse().ok()).collect();
                    l.place = v.try_into().ok();
                }
                Some("--new") => kind = it.next().and_then(|s| NewKind::from_key(s.to_str()?)),
                Some("--name") => spec.name = it.next().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                Some("--source") => spec.source = it.next().and_then(|s| NewSource::from_key(s.to_str()?)).unwrap_or_default(),
                Some("--sheet") => spec.sheet = true,
                Some(o) if o.starts_with("--") => {}
                _ => {
                    if l.file.is_none() {
                        l.file = Some(a.into());
                    }
                }
            }
        }
        l.new = kind.map(|kind| NewSpec { kind, ..spec });
        l
    }

    /// The arguments that `parse` reads back.
    pub fn args(&self) -> Vec<OsString> {
        let mut v: Vec<OsString> = vec![];
        if self.extra {
            v.push("--new-window".into());
        }
        if let Some([x, y, w, h]) = self.place {
            v.extend(["--place".into(), format!("{x:.0},{y:.0},{w:.0},{h:.0}").into()]);
        }
        if let Some(n) = &self.new {
            v.extend(["--new".into(), n.kind.key().into(), "--name".into(), n.name.clone().into(), "--source".into(), n.source.key().into()]);
            if n.sheet {
                v.push("--sheet".into());
            }
        }
        v.extend(self.file.clone().map(|p| p.into_os_string()));
        v
    }
}

/// Answer to "Änderungen speichern?".
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SaveAnswer {
    Save,
    Discard,
    Cancel,
}

/// Unsaved work the question before closing asks about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unsaved {
    /// part, assembly, drawing or idea
    Model,
    Draft2d,
    Board,
}

impl App {
    /// Opens another SolidWork window next to this one.
    pub fn open_window(&mut self, new: Option<NewSpec>, file: Option<PathBuf>) {
        // a little to the side, each one further, so that all can be seen
        self.windows_opened += 1;
        let step = 30.0 * ((self.windows_opened - 1) % 8 + 1) as f32;
        let place = self.win_place.map(|[x, y, w, h]| [x + step, y + step, w, h]);
        let l = Launch { extra: true, place, new, file };
        if !self.can_spawn {
            self.asked_windows.push(l);
            return;
        }
        let r = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).args(l.args()).stdin(std::process::Stdio::null()).spawn());
        match r {
            Ok(mut child) => {
                if let (Some(p), None) = (l.file, l.new) {
                    self.starting.push((child.id(), p, std::time::Instant::now()));
                }
                // collected when it closes; it outlives this window if that one closes first
                std::thread::spawn(move || child.wait());
                self.say("Neues Fenster wird geöffnet.", MsgKind::Info);
            }
            Err(e) => self.say(format!("Neues Fenster konnte nicht geöffnet werden: {}", e), MsgKind::Error),
        }
    }

    /// The Startseite with nothing behind it: the next file or new model goes in here.
    pub fn is_blank(&self) -> bool {
        self.creo.home && self.open_job.is_none() && !self.page_open() && !self.has_unsaved() && !crate::draft::dirty(&self.d2.s)
    }

    /// Opens a file the way the user means it: the window that has it comes to the front, an
    /// empty window takes it, and otherwise it gets a window of its own.
    pub fn open_file(&mut self, p: PathBuf) {
        use crate::filetypes as ft;
        let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        if !p.exists() {
            self.say(format!("{} gibt es nicht mehr.", p.display()), MsgKind::Error);
            return;
        }
        let kind = ft::path_ext(&p);
        // materials, macros, libraries … are applied to the open model; a Creo file only
        // shows its information
        if creo::is_creo_file(&name) || kind.is_some_and(|k| matches!(k, ft::MATERIAL | ft::LIBRARY | ft::RENDER | ft::WIRING | ft::BOM | ft::MACRO)) {
            self.load(p);
            return;
        }
        if self.shows(&p) {
            self.show_open(&p);
            return;
        }
        if let Some(pid) = self.window_with(&p) {
            self.go_to_window(pid, &p);
            return;
        }
        // studies and animations are part of their model: they go where it is open
        if let Some(k @ (ft::SIM | ft::ANIM)) = kind {
            if let Some(m) = toolfiles::model_of(&p, k) {
                if self.shows(&m) {
                    self.load(p);
                    return;
                }
                if let Some(pid) = self.window_with(&m) {
                    self.go_to_window(pid, &p);
                    return;
                }
            }
        }
        // (the board of the last session waits behind the Startseite)
        if self.is_blank() && !(kind == Some(ft::SCHEMATIC) && self.pcb.unsaved()) {
            self.load(p);
        } else {
            self.open_window(None, Some(p));
        }
    }

    /// The files open in this window.
    pub fn open_files(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self.open_job.iter().map(|j| j.path.clone()).collect();
        if self.creo.home {
            return v;
        }
        if let Some(i) = &self.idea {
            v.extend(i.path.clone());
            return v;
        }
        if let Some(f) = &self.format {
            v.extend(f.path.clone());
            return v;
        }
        v.extend(self.drw.as_ref().and_then(|d| d.path.clone()));
        v.extend(self.d2.path.clone().or_else(|| self.d2_source.clone()));
        v.extend(self.tool_docs.iter().filter(|d| d.2 == self.tool_doc_owner(d.0)).map(|d| d.1.clone()));
        if self.path.is_some() && self.path != self.guest_model {
            v.extend(self.path.clone());
        }
        // the assembly behind an opened component
        v.extend(self.editing_from_asm().and_then(|o| o.path.clone()));
        if self.path.is_none() {
            v.extend(self.source_file.clone());
        }
        v
    }

    fn shows(&self, p: &std::path::Path) -> bool {
        self.open_files().iter().any(|q| toolfiles::same_file(p, q))
    }

    /// What a tool's project file belongs to: it counts as open while that is.
    fn tool_doc_owner(&self, kind: &str) -> String {
        if kind == crate::filetypes::SCHEMATIC {
            self.pcb.project.name.clone()
        } else {
            format!("{}|{}", self.path.as_deref().map(|p| p.display().to_string()).unwrap_or_default(), self.data.name)
        }
    }

    /// Notes that `path` is now the project file of its tool.
    pub(super) fn tool_doc(&mut self, kind: &'static str, path: &std::path::Path) {
        use crate::filetypes as ft;
        if matches!(kind, ft::SLICE | ft::CAM | ft::SIM | ft::ANIM | ft::SCHEMATIC) {
            self.tool_docs.retain(|d| d.0 != kind);
            self.tool_docs.push((kind, path.to_path_buf(), self.tool_doc_owner(kind)));
        }
    }

    /// Another window that has `p` open.
    fn window_with(&mut self, p: &std::path::Path) -> Option<u32> {
        let r = self.registry.as_ref()?;
        if let Some(pid) = openfiles::find(&r.dir, r.me, p) {
            return Some(pid);
        }
        self.starting.retain(|s| s.2.elapsed().as_secs() < 10);
        self.starting.iter().find(|s| toolfiles::same_file(&s.1, p)).map(|s| s.0)
    }

    fn go_to_window(&mut self, pid: u32, p: &std::path::Path) {
        let Some(r) = &self.registry else { return };
        match openfiles::ask(&r.dir, pid, p) {
            Ok(()) => {
                crate::macos_open::activate(pid);
                let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                self.say(format!("{name} ist schon offen: das Fenster kommt nach vorn."), MsgKind::Info);
            }
            Err(e) => self.say(format!("Das andere Fenster ist nicht erreichbar: {e}"), MsgKind::Error),
        }
    }

    /// Brings a file that is open in this window into view.
    fn show_open(&mut self, p: &std::path::Path) {
        use crate::filetypes as ft;
        let is = |q: &Option<PathBuf>| q.as_deref().is_some_and(|q| toolfiles::same_file(p, q));
        if !self.page_open() && !self.creo.home {
            let tool = self.tool_docs.iter().find(|d| toolfiles::same_file(p, &d.1)).map(|d| d.0);
            if self.drw.as_ref().is_some_and(|d| is(&d.path)) {
                if !self.drawing_active() {
                    self.drawing_return();
                }
            } else if self.busy() {
                // the feature being edited stays in view
            } else {
                if self.drawing_active() {
                    self.drawing_open_model();
                }
                match tool {
                    Some(ft::SLICE) => self.print_open(),
                    Some(ft::CAM) => self.cnc_open(),
                    Some(ft::SCHEMATIC) => self.pcb_open(),
                    Some(ft::SIM) => self.tab = Tab::LiveSim,
                    Some(ft::ANIM) => self.mech_open(),
                    _ if is(&self.d2.path) || is(&self.d2_source) => self.d2_open(),
                    _ => self.tab = Tab::Model,
                }
            }
        }
        let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        self.say(format!("{name} ist in diesem Fenster schon offen."), MsgKind::Info);
    }

    /// Datei ▸ Neu uses the model open here.
    fn new_uses_model(&self, n: &NewSpec) -> bool {
        self.new_has_part() && (n.kind == NewKind::Mould || (matches!(n.kind, NewKind::Slicer | NewKind::Cnc) && n.source == NewSource::OpenModel))
    }

    /// Whether Datei ▸ Neu creates `n` in this window: in an empty one, and when it needs a
    /// model that is only here.
    pub fn new_here(&self, n: &NewSpec) -> bool {
        if n.kind == NewKind::Drawing {
            return true;
        }
        if self.is_blank() {
            return !(n.kind == NewKind::Pcb && self.pcb.unsaved());
        }
        // another window reads the open model from its file
        self.new_uses_model(n) && (self.path.is_none() || self.has_unsaved())
    }

    /// OK in Datei ▸ Neu. False when the user kept the unsaved work of now.
    pub fn create(&mut self, n: &NewSpec) -> bool {
        if self.new_here(n) {
            return self.create_new(n);
        }
        let file = if self.new_uses_model(n) { self.path.clone() } else { None };
        self.open_window(Some(n.clone()), file);
        true
    }

    /// Carries out the command line of this window.
    pub fn launch(&mut self, l: Launch) {
        // Notizbuch ▸ Neues Teil damit
        let notebook = l.file.clone().filter(|p| l.new.is_some() && crate::filetypes::path_ext(p) == Some(crate::filetypes::NOTEBOOK));
        if let Some(p) = l.file.filter(|p| p.exists() && notebook.is_none()) {
            if l.new.is_some() {
                // something new made from this part: it has to be there first
                self.load_now(p);
                self.guest_model = self.path.clone();
            } else {
                self.load(p);
            }
        }
        if let Some(n) = l.new {
            self.create_new(&n);
            if let Some(p) = notebook {
                self.take_notebook(&p);
            }
        }
        self.tell_windows();
    }

    fn tell_windows(&mut self) {
        let files = self.open_files();
        if let Some(r) = &mut self.registry {
            r.set(files);
        }
    }

    /// `load` that is finished when it returns.
    pub fn load_now(&mut self, p: PathBuf) {
        let was = std::mem::replace(&mut self.async_preview, false);
        self.load(p);
        self.async_preview = was;
    }

    /// Keys of every screen: ⇧⌘N new window, ⌘W close the window.
    pub(super) fn window_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        let place = ctx.input(|i| {
            let v = i.viewport();
            v.outer_rect.zip(v.inner_rect).map(|(o, r)| [o.left(), o.top(), r.width(), r.height()])
        });
        self.win_place = place.or(self.win_place);
        self.tell_windows();
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::N)) {
            self.open_window(None, None);
        }
        // (⌘W closes the page of an idea, notebook or format, see pagebar.rs)
        if !self.page_open() && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    pub fn unsaved_work(&self) -> Vec<Unsaved> {
        let mut v = vec![];
        if self.has_unsaved() {
            v.push(Unsaved::Model);
        }
        if crate::draft::dirty(&self.d2.s) {
            v.push(Unsaved::Draft2d);
        }
        // the first window keeps its board in the settings until the next start
        if self.extra_window && self.pcb.unsaved() {
            v.push(Unsaved::Board);
        }
        v
    }

    /// Every way to close (close button, ⌘W, ⌘Q, Dock, Datei ▸ Beenden) ends here. The window
    /// stays open until the question in it (`close_question_ui`) is answered.
    pub(super) fn close_tick(&mut self, ctx: &egui::Context) {
        let quit = crate::macos_open::take_quit();
        let close = ctx.input(|i| i.viewport().close_requested());
        if !(quit || close) || self.close_confirmed || std::env::var_os("FREO_EXIT").is_some() {
            return;
        }
        if close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        // a session is left (or ended for all) before the window goes
        if self.collab_closing() {
            return;
        }
        if self.close_ask.is_none() {
            self.close_ask = Some(self.unsaved_work());
        }
        // asked from the Dock, the window may be minimised or behind others
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// One answer to the question; true when the window may close now.
    pub fn answer_close(&mut self, a: SaveAnswer) -> bool {
        let Some(mut open) = self.close_ask.take() else { return false };
        if a == SaveAnswer::Cancel {
            return false;
        }
        if !open.is_empty() {
            let u = open.remove(0);
            if a == SaveAnswer::Save {
                let n = self.questions.len();
                match u {
                    Unsaved::Model => self.save(false),
                    Unsaved::Draft2d => self.d2_save(false),
                    Unsaved::Board => self.save_tool_file(crate::filetypes::SCHEMATIC),
                }
                // saving failed or needs a file name first: the window stays open
                if self.unsaved_work().contains(&u) {
                    if self.questions.len() > n {
                        // "Ersetzen?" comes first
                        self.after_question(n, move |app| {
                            if !app.unsaved_work().contains(&u) {
                                app.close_ask = Some(open);
                            }
                        });
                    }
                    return false;
                }
            }
            if !open.is_empty() {
                self.close_ask = Some(open);
                return false;
            }
        }
        true
    }

    /// The question before closing: about each unsaved piece of work or, when everything is
    /// saved, whether to close at all. In the window itself, so it is clear which one is meant.
    pub(super) fn close_question_ui(&mut self, ctx: &egui::Context) {
        let Some(open) = self.close_ask.clone() else { return };
        let name = open.first().map(|u| match u {
            Unsaved::Model => self.unsaved_name(),
            Unsaved::Draft2d => crate::draft::title(&self.d2.s),
            Unsaved::Board => format!("der Platine {}", self.pcb.project.name),
        });
        let mut answer = std::mem::take(&mut self.close_key);
        let open = dlgkit::Dlg::new("close_question", "Fenster schließen").modal().width(420.0).show(ctx, |ui| {
            match &name {
                Some(n) => ui.label(format!("Änderungen an {n} sind nicht gespeichert. Vor dem Schließen speichern?")),
                None => ui.label("Möchten Sie dieses SolidWork-Fenster wirklich schließen?"),
            };
            let right: &[(&str, bool)] = if name.is_some() { &[("Speichern", true), ("Nicht speichern", true), ("Abbrechen", true)] } else { &[("Fenster schließen", true), ("Abbrechen", true)] };
            match dlgkit::footer(ui, &[], right) {
                Some("Speichern") => answer = Some(SaveAnswer::Save),
                Some("Abbrechen") => answer = Some(SaveAnswer::Cancel),
                Some(_) => answer = Some(SaveAnswer::Discard),
                None => {}
            }
        });
        if !open {
            answer = Some(SaveAnswer::Cancel);
        }
        if let Some(a) = answer {
            if self.answer_close(a) {
                self.close_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint();
        }
    }

    /// While the question is open the keyboard belongs to it: Enter saves (or closes), Esc
    /// goes back, and nothing reaches the model behind it.
    pub(super) fn close_question_keys(&mut self, ctx: &egui::Context) {
        let Some(open) = &self.close_ask else { return };
        let yes = if open.is_empty() { SaveAnswer::Discard } else { SaveAnswer::Save };
        self.close_key = question::take_keys(ctx).map(|enter| if enter { yes } else { SaveAnswer::Cancel });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_round_trip() {
        for l in [
            Launch::default(),
            Launch { extra: true, place: Some([10.0, -20.0, 1440.0, 900.0]), new: None, file: Some("/tmp/a b.swprt".into()) },
            Launch { extra: true, place: None, new: Some(NewSpec { kind: NewKind::Slicer, name: "HALTER 2".into(), source: NewSource::File, sheet: false }), file: None },
            Launch { extra: false, place: None, new: Some(NewSpec { kind: NewKind::Part, name: "--X".into(), source: NewSource::OpenModel, sheet: true }), file: None },
        ] {
            assert_eq!(Launch::parse(l.args()), l);
        }
        for k in NewKind::ALL {
            assert_eq!(NewKind::from_key(k.key()), Some(k));
        }
    }

    #[test]
    fn a_new_window_starts_with_what_was_asked_for() {
        let mut app = App::new(None);
        app.go_home();
        app.launch(Launch { new: Some(NewSpec { kind: NewKind::Pcb, name: "STEUERUNG".into(), ..Default::default() }), extra: true, ..Default::default() });
        assert!(app.pcb.open && !app.creo.home && app.pcb.project.name == "STEUERUNG");
    }

    #[test]
    fn closing_asks_about_everything_first() {
        let mut app = App::new(None);
        app.leave_home();
        // nothing unsaved: one plain question
        app.close_ask = Some(app.unsaved_work());
        assert!(!app.answer_close(SaveAnswer::Cancel) && app.close_ask.is_none());
        app.close_ask = Some(vec![]);
        assert!(app.answer_close(SaveAnswer::Discard));
        // two pieces of work: two questions, and "Abbrechen" at the second keeps the window
        app.close_ask = Some(vec![Unsaved::Model, Unsaved::Board]);
        assert!(!app.answer_close(SaveAnswer::Discard));
        assert_eq!(app.close_ask, Some(vec![Unsaved::Board]));
        assert!(!app.answer_close(SaveAnswer::Cancel) && app.close_ask.is_none());
        // a board without a file asks for its name first: the window stays
        app.extra_window = true;
        app.pcb.project.board.rect_outline(0.0, 0.0, 70.0, 40.0);
        app.close_ask = Some(app.unsaved_work());
        assert!(!app.answer_close(SaveAnswer::Save) && app.creo.browser.is_some());
    }

    #[test]
    fn closing_knows_all_unsaved_work() {
        let mut app = App::new(None);
        app.leave_home();
        app.extra_window = true;
        assert_eq!(app.unsaved_work(), vec![]);
        app.pcb_open();
        assert_eq!(app.unsaved_work(), vec![], "opening the board editor is not a change");
        app.pcb.project.board.rect_outline(0.0, 0.0, 70.0, 40.0);
        app.dirty = true;
        assert_eq!(app.unsaved_work(), vec![Unsaved::Model, Unsaved::Board]);
        // the first window's board is kept in the settings
        app.extra_window = false;
        assert_eq!(app.unsaved_work(), vec![Unsaved::Model]);
    }

    /// A saved part in `dir`.
    fn part_file(dir: &std::path::Path, name: &str) -> PathBuf {
        let mut d = demo::bracket();
        d.name = name.to_uppercase();
        let p = dir.join(format!("{name}.swprt"));
        std::fs::write(&p, serde_json::to_string(&d).unwrap()).unwrap();
        p
    }

    #[test]
    fn a_file_gets_its_own_window_once() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (part_file(t.path(), "a"), part_file(t.path(), "b"));
        let mut app = App::new(None);
        app.go_home();
        // the empty Startseite takes the first one
        app.open_file(a.clone());
        assert!(app.asked_windows.is_empty() && app.data.name == "A" && app.open_files() == vec![a.clone()]);
        // the next one gets a window, also with unsaved changes here: they are not touched
        app.dirty = true;
        app.open_file(b.clone());
        assert_eq!(app.asked_windows.pop().unwrap().file, Some(b.clone()));
        assert!(app.data.name == "A" && app.dirty);
        // the same one again only comes into view
        app.print_open();
        app.open_file(a.clone());
        assert!(app.asked_windows.is_empty() && app.tab == Tab::Model && app.dirty);
        // open in another window: that one is asked to show it
        let dir = t.path().join("windows");
        let (tx, rx) = std::sync::mpsc::channel();
        let mut other = openfiles::Registry::start(dir.clone(), 1, move |p| tx.send(p).unwrap()).unwrap();
        other.set(vec![b.clone()]);
        app.registry = Some(openfiles::Registry::start(dir, 2, |_| {}).unwrap());
        app.open_file(b.clone());
        assert!(app.asked_windows.is_empty());
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(), b.canonicalize().unwrap());
    }

    #[test]
    fn project_files_have_their_own_windows() {
        let t = tempfile::tempdir().unwrap();
        let a = part_file(t.path(), "a");
        let slice = t.path().join("a.swslice");
        let mut app = App::new(None);
        app.leave_home();
        app.load_now(a.clone());
        app.save_tool_file_to(crate::filetypes::SLICE, &slice);
        // saved here: part and print project are both in this window
        assert_eq!(app.open_files(), vec![slice.clone(), a.clone()]);
        // opened by itself, the window is the project's; the part can have its own
        let mut b = App::new(None);
        b.go_home();
        b.open_file(slice.clone());
        assert!(b.print.open && b.open_files() == vec![slice.clone()]);
        b.open_file(a.clone());
        assert_eq!(b.asked_windows.pop().unwrap().file, Some(a));
        // closed again, nothing counts as open
        b.go_home();
        assert!(b.open_files().is_empty());
    }

    #[test]
    fn neu_opens_a_window_unless_this_one_is_empty() {
        let t = tempfile::tempdir().unwrap();
        let a = part_file(t.path(), "a");
        let mut app = App::new(None);
        app.go_home();
        assert!(app.create(&spec(NewKind::Part, NewSource::Empty)));
        assert!(app.asked_windows.is_empty() && app.data.name == "NEU1");
        for k in [NewKind::Part, NewKind::Assembly, NewKind::Pcb, NewKind::Draft2d, NewKind::Slicer, NewKind::Format, NewKind::Notebook] {
            let n = spec(k, NewSource::Empty);
            assert!(app.create(&n));
            assert_eq!(app.asked_windows.pop().unwrap().new, Some(n));
        }
        // a project of the open part takes its file along; unsaved, it can only be made here
        app.load_now(a.clone());
        app.create(&spec(NewKind::Cnc, NewSource::OpenModel));
        assert_eq!(app.asked_windows.pop().unwrap().file, Some(a));
        app.dirty = true;
        app.create(&spec(NewKind::Cnc, NewSource::OpenModel));
        assert!(app.asked_windows.is_empty() && app.cnc.open);
    }

    fn spec(kind: NewKind, source: NewSource) -> NewSpec {
        NewSpec { kind, name: "NEU1".into(), source, sheet: false }
    }

    #[test]
    fn format_and_notebook_are_made_from_neu() {
        let t = tempfile::tempdir().unwrap();
        let mut app = App::new(None);
        app.work_dir = t.path().into();
        app.go_home();
        assert!(app.create_new(&spec(NewKind::Format, NewSource::Empty)));
        assert!(app.format.is_some() && !app.creo.home);
        app.go_home();
        assert!(app.create_new(&spec(NewKind::Notebook, NewSource::Empty)));
        assert!(app.format.is_none() && app.idea.as_ref().unwrap().data.book.is_some());
    }

    #[test]
    fn new_print_and_machining_projects() {
        let mut app = App::new(None);
        app.go_home();
        // from the Startseite: an empty part and the slicer
        assert!(app.create_new(&spec(NewKind::Slicer, NewSource::Empty)));
        assert!(app.print.open && app.tab == Tab::Print && !app.creo.home && app.data.name == "NEU1");
        // the open part, straight from the slicer into a CNC project
        app.data = demo::bracket();
        app.regenerate(false);
        app.print.placement.center = Some([1.0, 2.0]);
        assert!(app.create_new(&spec(NewKind::Cnc, NewSource::OpenModel)));
        assert!(app.cnc.open && !app.print.open && app.data.name == "BRACKET");
        assert_eq!(app.cnc.project, Some(("NEU1".into(), "BRACKET".into())));
        assert!(app.create_new(&spec(NewKind::Slicer, NewSource::OpenModel)));
        assert!(app.print.open && app.print.placement.center.is_none());
        // a file is asked for first
        assert!(app.create_new(&spec(NewKind::Cnc, NewSource::File)));
        assert!(app.creo.browser.is_some() && !app.cnc.open);
    }

    #[test]
    fn neu_proposes_what_is_being_worked_on() {
        let mut app = App::new(None);
        app.leave_home();
        for (t, k) in [(Tab::Pcb, NewKind::Pcb), (Tab::Print, NewKind::Slicer), (Tab::Cnc, NewKind::Cnc), (Tab::Model, NewKind::Part)] {
            app.tab = t;
            app.confirm_new();
            assert_eq!(app.new_dialog.take().unwrap().spec.kind, k);
        }
    }

    #[test]
    fn an_untouched_board_is_no_work() {
        let mut a = App::new(None);
        a.leave_home();
        a.pcb_open();
        // the first window's board comes back from the settings
        let mut b = App::new(None);
        b.pcb.load_json(&a.pcb.to_json());
        assert!(!b.pcb.unsaved());
        b.pcb.project.board.rect_outline(0.0, 0.0, 70.0, 40.0);
        assert!(b.pcb.unsaved());
        b.pcb.mark_clean();
        assert!(!b.pcb.unsaved());
    }
}
