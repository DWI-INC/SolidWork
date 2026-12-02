//! Startseite commands beyond opening files: models kept in the session (In Sitzung, Nicht
//! angezeigte löschen), Serververwaltung and the Netzwerk / Ordnerstruktur folders of the
//! navigator, Modelldarstellung and Systemfarbeffekt, trail files (recorded while working,
//! played back with Traildatei abspielen), the quick access toolbar and the Fenster menu.

use super::creo::{fs_menu, volumes, Background, BrowsePurpose, OpenKind, SpotQuery};
use super::dlgkit::{btn, chk, cwin, lbl, lbl_bold, pad, radio};
use super::icons::Icon;
use super::ribbon::{menu_row, menu_sep, menu_spacing, theme::*};
use super::*;
use eframe::egui::{self, pos2, vec2, Color32, RichText, Sense, Stroke};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SessionKind {
    Part,
    Assembly,
    Drawing,
}

impl SessionKind {
    fn icon(self) -> Icon {
        match self {
            SessionKind::Part => Icon::Part,
            SessionKind::Assembly => Icon::Assembly,
            SessionKind::Drawing => Icon::Drawing,
        }
    }
    fn ext(self) -> &'static str {
        match self {
            SessionKind::Part => "PRT",
            SessionKind::Assembly => "ASM",
            SessionKind::Drawing => "DRW",
        }
    }
}

/// A model that was open in this session and is no longer shown.
#[derive(Clone, Debug)]
pub struct SessionItem {
    pub name: String,
    pub kind: SessionKind,
    pub path: PathBuf,
}

/// "In Sitzung" (browse and reopen) or "Nicht angezeigte löschen" (tick and erase).
pub struct SessionDlg {
    pub erase: bool,
    pub checked: Vec<bool>,
    pub sel: Option<usize>,
}

/// A file server or shared folder of the Serververwaltung.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Server {
    pub name: String,
    /// folder path, or smb:// afp:// nfs:// address
    pub addr: String,
}

#[derive(Default)]
pub struct ServerDlg {
    pub sel: Option<usize>,
    pub adding: bool,
    pub name: String,
    pub addr: String,
    pub error: Option<String>,
}

/// Model display options as stored in the settings.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct DisplayOpts {
    pub style: usize,
    pub planes: bool,
    pub axes: bool,
    pub points: bool,
    pub csys: bool,
    pub curves: bool,
    pub tags: bool,
    pub spin: bool,
    pub transparent: bool,
    pub suppressed: bool,
}

impl Default for DisplayOpts {
    fn default() -> Self {
        DisplayOpts { style: 1, planes: true, axes: true, points: true, csys: true, curves: true, tags: true, spin: true, transparent: false, suppressed: true }
    }
}

pub struct ColorsDlg {
    /// 0 Standard, 1 Weiss, 2 Dunkel, 3 Benutzerdefiniert
    pub choice: usize,
    pub top: [u8; 3],
    pub bot: [u8; 3],
    pub orig: Background,
}

/// A trail file being played back.
pub struct TrailPlay {
    pub name: String,
    pub lines: Vec<String>,
    pub pos: usize,
    pub wait_until: Option<std::time::Instant>,
    pub done: usize,
    pub failed: usize,
}

/// What happens once the Open dialog started from the Startseite has opened a model.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AfterOpen {
    Moldbase,
}

pub const QA_ITEMS: [(&str, &str); 9] = [
    ("new", "Neu"),
    ("save", "Speichern"),
    ("export", "Kopie speichern / Exportieren"),
    ("open", "Öffnen"),
    ("undo", "Rückgängig"),
    ("redo", "Wiederholen"),
    ("regen", "Regenerieren"),
    ("windows", "Fenster"),
    ("close", "Schließen"),
];

#[derive(Default)]
pub struct HomeUi {
    pub session: Vec<SessionItem>,
    pub session_dlg: Option<SessionDlg>,
    pub servers: Vec<Server>,
    pub server_dlg: Option<ServerDlg>,
    pub display_dlg: Option<DisplayOpts>,
    pub colors_dlg: Option<ColorsDlg>,
    /// the Einstellungen window, open at this page
    pub settings: Option<super::settings::SetPage>,
    /// the user switched trail recording off
    pub trail_off: bool,
    /// quick access buttons the user switched off
    pub qa_hidden: Vec<String>,
    pub common_closed: bool,
    pub net_open: bool,
    pub tree_open: bool,
    pub tree_expanded: HashSet<PathBuf>,
    tree_cache: HashMap<PathBuf, Vec<PathBuf>>,
    net_cache: Option<(std::time::Instant, Vec<PathBuf>)>,
    /// trail recording is on (the app, not tests or demos)
    pub trail_rec: bool,
    trail_file: Option<PathBuf>,
    pub trail_play: Option<TrailPlay>,
    pub after_open: Option<AfterOpen>,
}

impl HomeUi {
    pub fn qa_shown(&self, id: &str) -> bool {
        !self.qa_hidden.iter().any(|h| h == id)
    }

    pub fn settings_json(&self) -> String {
        serde_json::json!({ "servers": self.servers, "qa_hidden": self.qa_hidden, "trail_off": self.trail_off }).to_string()
    }

    pub fn load_settings(&mut self, s: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(s) else { return };
        if let Some(sv) = v.get("servers").and_then(|x| serde_json::from_value::<Vec<Server>>(x.clone()).ok()) {
            self.servers = sv;
        }
        if let Some(q) = v.get("qa_hidden").and_then(|x| serde_json::from_value::<Vec<String>>(x.clone()).ok()) {
            self.qa_hidden = q;
        }
        if let Some(t) = v.get("trail_off").and_then(|x| x.as_bool()) {
            self.trail_off = t;
            if t {
                self.trail_rec = false;
            }
        }
    }
}

/// Folder where SolidWork writes its trail files (one per run, the last 20 are kept).
pub fn trail_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("SOLIDWORK_TRAIL_DIR") {
        return PathBuf::from(d);
    }
    let h = std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    if cfg!(target_os = "macos") {
        h.join("Library/Application Support/SolidWork/Trails")
    } else {
        h.join(".solidwork/trails")
    }
}

/// The local folder of a server: the folder itself, or the mounted share of an smb:// address.
pub fn server_path(addr: &str) -> Option<PathBuf> {
    let a = addr.trim();
    if a.contains("://") {
        let share = a.split("://").nth(1)?.trim_end_matches('/').rsplit('/').next()?.replace("%20", " ");
        let p = PathBuf::from("/Volumes").join(share);
        return p.is_dir().then_some(p);
    }
    let p = match a.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest),
        None => PathBuf::from(a),
    };
    p.is_dir().then_some(p)
}

/// Mounted network shares (SMB, AFP, NFS, WebDAV).
fn network_mounts() -> Vec<PathBuf> {
    let Ok(o) = std::process::Command::new("mount").output() else { return vec![] };
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter(|l| ["(smbfs", "(afpfs", "(nfs", "(webdav", "(cifs"].iter().any(|t| l.contains(t)))
        .filter_map(|l| l.split(" on ").nth(1).and_then(|r| r.rsplit_once(" (")).map(|(p, _)| PathBuf::from(p)))
        .collect()
}

fn subfolders(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(p)
        .map(|rd| rd.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).filter(|p| p.is_dir()).take(300).collect())
        .unwrap_or_default();
    v.sort_by_key(|p| p.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default());
    v
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Macintosh HD".into())
}

/// Collapsible section title of the navigator ("▾  Gemeinsame Ordner").
pub fn section_title(ui: &mut egui::Ui, title: &str, open: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 0.0, Color32::from_rgb(232, 241, 250));
    }
    let t = format!("  {}  {}", if open { "▾" } else { "▸" }, title);
    ui.painter().text(pos2(r.left(), r.center().y), egui::Align2::LEFT_CENTER, &t, egui::FontId::proportional(13.5), TEXT);
    ui.painter().text(pos2(r.left() + 0.4, r.center().y), egui::Align2::LEFT_CENTER, &t, egui::FontId::proportional(13.5), TEXT);
    resp.clicked()
}

/// A drop-down below `anchor` that stays open while check rows are toggled.
pub fn sticky_menu(ui: &mut egui::Ui, key: &str, anchor: &egui::Response, f: impl FnOnce(&mut egui::Ui)) {
    let id = ui.make_persistent_id(("sticky_menu", key));
    if anchor.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    super::ribbon::demo_popup(ui, id, key);
    ui.scope(|ui| {
        let v = ui.visuals_mut();
        v.menu_corner_radius = egui::CornerRadius::same(3);
        v.window_fill = Color32::WHITE;
        v.window_stroke = Stroke::new(1.0_f32, Color32::from_rgb(200, 204, 208));
        ui.spacing_mut().menu_margin = egui::Margin::ZERO;
        egui::popup_below_widget(ui, id, anchor, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
            menu_spacing(ui);
            ui.set_min_width(240.0);
            f(ui)
        });
    });
}

impl App {
    // ---------------- session ----------------

    /// The model shown now, as it would be listed in the session.
    fn displayed_item(&self) -> Option<SessionItem> {
        if self.creo.home || self.idea.is_some() {
            return None;
        }
        if let Some(d) = self.drw.as_ref().filter(|d| d.active) {
            return d.path.clone().map(|p| SessionItem { name: d.data.name.clone(), kind: SessionKind::Drawing, path: p });
        }
        if let Some(a) = &self.asm {
            if a.editing.is_none() {
                return self.path.clone().map(|p| SessionItem { name: a.data.name.clone(), kind: SessionKind::Assembly, path: p });
            }
        }
        self.path.clone().map(|p| SessionItem { name: self.data.name.clone(), kind: SessionKind::Part, path: p })
    }

    /// Keeps the model being closed or replaced in the session (Creo keeps it until erased).
    pub fn remember_in_session(&mut self) {
        let mut items = vec![];
        items.extend(self.displayed_item());
        // a drawing in the background of its model, the assembly of a part opened from it
        if let Some(d) = self.drw.as_ref().filter(|d| !d.active) {
            items.extend(d.path.clone().map(|p| SessionItem { name: d.data.name.clone(), kind: SessionKind::Drawing, path: p }));
        }
        for it in items {
            self.creo.hm.session.retain(|s| s.path != it.path);
            self.creo.hm.session.insert(0, it);
        }
        self.creo.hm.session.truncate(40);
    }

    /// A model was opened: it is displayed, so it is no longer "nicht angezeigt".
    pub fn session_opened(&mut self, p: &Path) {
        self.creo.hm.session.retain(|s| s.path != p);
    }

    pub fn open_session_item(&mut self, p: PathBuf) {
        if !p.exists() {
            self.say(format!("{} gibt es nicht mehr.", p.display()), MsgKind::Error);
            self.creo.hm.session.retain(|s| s.path != p);
            return;
        }
        if self.busy() {
            self.say("Zuerst das aktive KE abschließen.", MsgKind::Warning);
            return;
        }
        if self.creo.home || self.confirm_discard() {
            self.load(p);
        }
    }

    pub fn open_session_dialog(&mut self, erase: bool) {
        let n = self.creo.hm.session.len();
        self.creo.hm.session_dlg = Some(SessionDlg { erase, checked: vec![true; n], sel: None });
    }

    /// Nicht angezeigte aus der Sitzung löschen: the ticked models plus what is cached for them.
    fn erase_session(&mut self, checked: &[bool]) {
        let mut n = 0;
        let mut keep = vec![];
        for (i, it) in std::mem::take(&mut self.creo.hm.session).into_iter().enumerate() {
            if checked.get(i).copied().unwrap_or(false) {
                n += 1;
            } else {
                keep.push(it);
            }
        }
        self.creo.hm.session = keep;
        let mut extra = 0;
        if self.creo.home {
            extra += self.undo.len() + self.redo.len();
            self.undo.clear();
            self.redo.clear();
            self.regen_cache.clear();
            self.asm = None;
            self.drw = None;
        }
        extra += self.creo.clip_features.len();
        self.creo.clip_features.clear();
        self.hl_cache = [None, None];
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join("freo_thumbs"));
        let msg = match (n, extra) {
            (0, 0) => "Keine nicht angezeigten Objekte in der Sitzung – Zwischenspeicher geleert.".to_string(),
            (n, _) => format!("{} nicht angezeigte{} Objekt{} aus der Sitzung gelöscht.", n, if n == 1 { "s" } else { "" }, if n == 1 { "" } else { "e" }),
        };
        self.say(msg, MsgKind::Success);
    }

    // ---------------- Startseite commands ----------------

    /// Suchen on the Startseite: find models on this Mac.
    pub fn home_search(&mut self) {
        self.open_in(None);
        if let Some(d) = &mut self.creo.open {
            d.pending = Some(("Creo-, STEP- und SolidWork-Dateien auf diesem Mac".into(), super::creo::spotlight(SpotQuery::Models, OpenKind::All)));
        }
    }

    /// Expert Moldbase from the Startseite: choose the part first.
    pub fn home_moldbase(&mut self) {
        self.creo.hm.after_open = Some(AfterOpen::Moldbase);
        self.open_in(Some(OpenKind::Part));
        self.say("Teil für Expert Moldbase wählen.", MsgKind::Prompt);
    }

    pub fn open_display_dialog(&mut self) {
        self.creo.hm.display_dlg = Some(self.display_opts());
    }

    pub fn display_opts(&self) -> DisplayOpts {
        DisplayOpts {
            style: Style::ALL.iter().position(|s| *s == self.style).unwrap_or(1),
            planes: self.show_planes,
            axes: self.show_axes,
            points: self.show_points,
            csys: self.show_csys,
            curves: self.show_curves,
            tags: self.show_tags,
            spin: self.show_spin,
            transparent: self.transparent,
            suppressed: self.show_suppressed,
        }
    }

    pub fn apply_display_opts(&mut self, o: DisplayOpts) {
        self.style = Style::ALL[o.style.min(Style::ALL.len() - 1)];
        self.show_planes = o.planes;
        self.show_axes = o.axes;
        self.show_points = o.points;
        self.show_csys = o.csys;
        self.show_curves = o.curves;
        self.show_tags = o.tags;
        self.show_spin = o.spin;
        self.transparent = o.transparent;
        self.show_suppressed = o.suppressed;
    }

    pub fn open_colors_dialog(&mut self) {
        let bg = self.creo.bg;
        let (t, b) = bg.colors();
        let choice = match bg {
            Background::Standard => 0,
            Background::White => 1,
            Background::Dark => 2,
            Background::Custom(..) => 3,
        };
        self.creo.hm.colors_dlg = Some(ColorsDlg { choice, top: [t.r(), t.g(), t.b()], bot: [b.r(), b.g(), b.b()], orig: bg });
    }

    pub fn set_background(&mut self, b: Background) {
        self.creo.bg = b;
        self.trail(format!("background {}", b.key()));
    }

    // ---------------- trail files ----------------

    /// Appends a command to this run's trail file.
    pub fn trail(&mut self, cmd: impl AsRef<str>) {
        if !self.creo.hm.trail_rec || self.creo.hm.trail_play.is_some() {
            return;
        }
        use std::io::Write;
        let file = match &self.creo.hm.trail_file {
            Some(f) => f.clone(),
            None => {
                let dir = trail_dir();
                if std::fs::create_dir_all(&dir).is_err() {
                    return;
                }
                // keep the newest 20 trail files
                let mut old: Vec<PathBuf> = std::fs::read_dir(&dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "txt")).collect()).unwrap_or_default();
                old.sort();
                while old.len() >= 20 {
                    let _ = std::fs::remove_file(old.remove(0));
                }
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
                let stamp = super::creo::local_stamp(now);
                let f = dir.join(format!("trail_{}.txt", stamp.replace([':', ' '], "-")));
                let head = format!("!SolidWork {} Traildatei\n!Gestartet {}\n", env!("CARGO_PKG_VERSION"), stamp);
                if std::fs::write(&f, head).is_err() {
                    return;
                }
                self.creo.hm.trail_file = Some(f.clone());
                f
            }
        };
        if let Ok(mut fh) = std::fs::OpenOptions::new().append(true).open(&file) {
            let _ = writeln!(fh, "{}", cmd.as_ref());
        }
    }

    pub fn pick_trail(&mut self) {
        let dir = trail_dir();
        let _ = std::fs::create_dir_all(&dir);
        self.browse(BrowsePurpose::Trail, dir, "");
    }

    pub fn start_trail(&mut self, p: PathBuf) {
        match std::fs::read_to_string(&p) {
            Ok(s) => {
                let lines: Vec<String> = s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('!')).map(str::to_string).collect();
                if lines.is_empty() {
                    self.say(format!("{} enthält keine Befehle.", p.display()), MsgKind::Warning);
                    return;
                }
                let name = file_name(&p);
                self.say(format!("Traildatei {} wird abgespielt ({} Befehle) …", name, lines.len()), MsgKind::Info);
                self.creo.hm.trail_play = Some(TrailPlay { name, lines, pos: 0, wait_until: None, done: 0, failed: 0 });
            }
            Err(e) => self.say(format!("Traildatei kann nicht gelesen werden: {}", e), MsgKind::Error),
        }
    }

    /// Runs the next trail command (one per frame, after dialogs it opened are closed).
    pub fn trail_tick(&mut self, ctx: &egui::Context) {
        // Expert Moldbase waiting for the part chosen on the Startseite
        if let Some(a) = self.creo.hm.after_open {
            if self.creo.open.is_none() {
                self.creo.hm.after_open = None;
                if a == AfterOpen::Moldbase && !self.creo.home && !self.in_asm() && !self.result.topo.polys.is_empty() {
                    self.open_moldbase();
                }
            }
        }
        let Some(tp) = &mut self.creo.hm.trail_play else { return };
        ctx.request_repaint();
        if let Some(t) = tp.wait_until {
            if std::time::Instant::now() < t {
                return;
            }
            tp.wait_until = None;
        }
        if self.creo.open.is_some() || self.creo.browser.is_some() || self.new_dialog.is_some() || self.creo.creo_file.is_some() || self.busy() {
            return;
        }
        let tp = self.creo.hm.trail_play.as_mut().unwrap();
        let Some(line) = tp.lines.get(tp.pos).cloned() else {
            let tp = self.creo.hm.trail_play.take().unwrap();
            let kind = if tp.failed == 0 { MsgKind::Success } else { MsgKind::Warning };
            self.say(format!("Traildatei {} abgespielt: {} Befehle ausgeführt, {} fehlgeschlagen.", tp.name, tp.done, tp.failed), kind);
            return;
        };
        tp.pos += 1;
        let (cmd, arg) = line.split_once(char::is_whitespace).map(|(a, b)| (a.to_lowercase(), b.trim().to_string())).unwrap_or((line.to_lowercase(), String::new()));
        let ok = match cmd.as_str() {
            "open" => {
                let p = PathBuf::from(&arg);
                if !p.exists() {
                    false
                } else if self.creo.home || self.confirm_discard() {
                    self.load(p);
                    true
                } else {
                    self.creo.hm.trail_play = None;
                    self.say("Traildatei abgebrochen.", MsgKind::Warning);
                    return;
                }
            }
            "new" => {
                let (what, name) = arg.split_once(char::is_whitespace).map(|(a, b)| (a.to_lowercase(), b.trim().to_string())).unwrap_or((arg.to_lowercase(), String::new()));
                if !self.creo.home && !self.confirm_discard() {
                    false
                } else {
                    match what.as_str() {
                        "part" => self.new_part_named(if name.is_empty() { "PRT0001" } else { &name }),
                        "assembly" => self.new_assembly(if name.is_empty() { "ASM0001" } else { &name }),
                        _ => {}
                    }
                    what == "part" || what == "assembly"
                }
            }
            "workdir" => {
                let p = PathBuf::from(&arg);
                if p.is_dir() {
                    self.work_dir = p.clone();
                    self.browser_dir = p;
                    true
                } else {
                    false
                }
            }
            "background" => match Background::from_key(&arg) {
                Some(b) => {
                    self.creo.bg = b;
                    true
                }
                None => false,
            },
            "close" | "home" => {
                if !self.creo.home {
                    self.close_model();
                }
                true
            }
            "save" => {
                if !self.creo.home {
                    self.save(false);
                }
                !self.creo.home
            }
            "regenerate" => {
                if !self.creo.home {
                    self.regenerate(true);
                }
                !self.creo.home
            }
            "fit" => {
                self.fit_pending = true;
                true
            }
            "style" => match arg.parse::<usize>().ok().and_then(|i| Style::ALL.get(i.wrapping_sub(1))) {
                Some(s) => {
                    self.style = *s;
                    true
                }
                None => false,
            },
            "wait" => {
                let ms = arg.parse::<u64>().unwrap_or(500).min(60_000);
                if let Some(tp) = &mut self.creo.hm.trail_play {
                    tp.wait_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(ms));
                }
                true
            }
            "message" => {
                self.say(arg.clone(), MsgKind::Info);
                true
            }
            _ => false,
        };
        if let Some(tp) = &mut self.creo.hm.trail_play {
            if ok {
                tp.done += 1;
            } else {
                tp.failed += 1;
            }
        }
        if !ok {
            self.say(format!("Trail: „{}“ konnte nicht ausgeführt werden.", line), MsgKind::Warning);
        }
    }

    // ---------------- menus ----------------

    /// Fenster drop-down of the quick access toolbar: the Startseite, the model shown and the
    /// models kept in the session.
    pub fn windows_menu(&mut self, ui: &mut egui::Ui, anchor: &egui::Response) {
        let cur = self.displayed_item();
        let session = self.creo.hm.session.clone();
        let mut act: Option<Option<PathBuf>> = None;
        super::ribbon::group_menu(ui, "qa_windows", anchor, |ui| {
            if menu_row(ui, Some(Icon::Windows), "Startseite", "", true, self.creo.home).clicked() {
                act = Some(None);
            }
            if !self.creo.home {
                let n = match &cur {
                    Some(c) => format!("{}.{} (Aktiv)", c.name.to_uppercase(), c.kind.ext()),
                    None => format!("{} (Aktiv)", self.data.name.to_uppercase()),
                };
                menu_row(ui, Some(Icon::Part), &n, "", true, true);
            }
            if !session.is_empty() {
                menu_sep(ui);
                for it in &session {
                    if menu_row(ui, Some(it.kind.icon()), &format!("{}.{}", it.name.to_uppercase(), it.kind.ext()), "", true, false).on_hover_text(it.path.display().to_string()).clicked() {
                        act = Some(Some(it.path.clone()));
                    }
                }
            }
            menu_sep(ui);
            if menu_row(ui, Some(Icon::Windows), "Objekte in Sitzung …", "", true, false).clicked() {
                self.open_session_dialog(false);
            }
        });
        match act {
            Some(None) if !self.creo.home => self.close_model(),
            Some(Some(p)) => self.open_session_item(p),
            _ => {}
        }
    }

    /// ▾ at the end of the quick access toolbar: which buttons it shows.
    pub fn qa_menu(&mut self, ui: &mut egui::Ui, anchor: &egui::Response) {
        let mut toggle: Option<&str> = None;
        let hidden = self.creo.hm.qa_hidden.clone();
        sticky_menu(ui, "qa_custom", anchor, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new("Schnellzugriff anpassen").size(12.5).color(LABEL));
            });
            ui.add_space(4.0);
            for (id, label) in QA_ITEMS {
                let on = !hidden.iter().any(|h| h == id);
                if super::ribbon::check_row(ui, Some(on), None, label) {
                    toggle = Some(id);
                }
            }
            menu_sep(ui);
            if menu_row(ui, None, "Alle anzeigen", "", !hidden.is_empty(), false).clicked() {
                toggle = Some("*");
            }
        });
        match toggle {
            Some("*") => self.creo.hm.qa_hidden.clear(),
            Some(id) => {
                if let Some(i) = self.creo.hm.qa_hidden.iter().position(|h| h == id) {
                    self.creo.hm.qa_hidden.remove(i);
                } else {
                    self.creo.hm.qa_hidden.push(id.to_string());
                }
            }
            None => {}
        }
    }

    /// ▾ right of the search on the tab strip.
    pub fn customize_menu(&mut self, ui: &mut egui::Ui, anchor: &egui::Response) {
        let min = self.creo.ribbon_min;
        let mut pick = None;
        super::ribbon::group_menu(ui, "tab_customize", anchor, |ui| {
            for (i, ic, label) in [
                (0, Icon::Up, if min { "Menüband maximieren" } else { "Menüband minimieren" }),
                (1, Icon::Windows, "Objekte in Sitzung …"),
                (2, Icon::ModelDisplay, "Modelldarstellung …"),
                (3, Icon::SysColors, "Systemfarbeffekt …"),
                (4, Icon::Options, "Maus- und Tastatursteuerung"),
                (5, Icon::Recent, "Meldungsprotokoll"),
                (6, Icon::Help, "Über SolidWork"),
                (7, Icon::Options, "Einstellungen …"),
            ] {
                if i == 4 || i == 1 || i == 7 {
                    menu_sep(ui);
                }
                if menu_row(ui, Some(ic), label, "", true, false).clicked() {
                    pick = Some(i);
                }
            }
        });
        match pick {
            Some(0) => {
                self.creo.ribbon_min = !min;
                self.creo.peek = false;
            }
            Some(1) => self.open_session_dialog(false),
            Some(2) | Some(3) => self.open_settings(Some(super::settings::SetPage::Display)),
            Some(4) => self.open_settings(Some(super::settings::SetPage::Input)),
            Some(7) => self.open_settings(None),
            Some(5) => self.windows.messages = true,
            Some(6) => self.windows.about = true,
            _ => {}
        }
    }

    // ---------------- navigator ----------------

    /// Netzwerk and Ordnerstruktur sections below Gemeinsame Ordner.
    pub fn home_nav_extra(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        if section_title(ui, "Netzwerk", self.creo.hm.net_open) {
            self.creo.hm.net_open = !self.creo.hm.net_open;
            self.creo.hm.net_cache = None;
        }
        if self.creo.hm.net_open {
            let fresh = self.creo.hm.net_cache.as_ref().is_some_and(|(t, _)| t.elapsed().as_secs() < 5);
            if !fresh {
                self.creo.hm.net_cache = Some((std::time::Instant::now(), network_mounts()));
            }
            let mounts = self.creo.hm.net_cache.as_ref().map(|c| c.1.clone()).unwrap_or_default();
            let mut rows: Vec<(Icon, String, Option<PathBuf>, String)> = vec![];
            for m in &mounts {
                rows.push((Icon::Globe, file_name(m), Some(m.clone()), m.display().to_string()));
            }
            for s in &self.creo.hm.servers {
                let p = server_path(&s.addr);
                if p.as_ref().is_some_and(|p| mounts.contains(p)) {
                    continue;
                }
                let tip = format!("{}{}", s.addr, if p.is_none() { " – nicht verbunden, Klick verbindet" } else { "" });
                rows.push((Icon::Server, s.name.clone(), p, tip));
            }
            for (icon, label, path, tip) in rows {
                let (r, _) = Self::paint_row(ui, 1, icon, &label, if path.is_some() { TEXT } else { DIM_TEXT }, false, false, None);
                let r = r.on_hover_text(tip.clone());
                if r.clicked() {
                    match path {
                        Some(p) => {
                            self.browser_dir = p;
                            self.open_in(None);
                        }
                        None => self.connect_server(tip.split(" – ").next().unwrap_or_default()),
                    }
                }
            }
            let (r, _) = Self::paint_row(ui, 1, Icon::Server, "Serververwaltung …", LABEL, false, false, None);
            if r.clicked() {
                self.creo.hm.server_dlg = Some(ServerDlg::default());
            }
        }
        ui.add_space(4.0);
        if section_title(ui, "Ordnerstruktur", self.creo.hm.tree_open) {
            self.creo.hm.tree_open = !self.creo.hm.tree_open;
        }
        if self.creo.hm.tree_open {
            let h = std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/"));
            let mut roots = vec![(Icon::Globe, "Benutzerordner".to_string(), h), (Icon::Save, "Macintosh HD".to_string(), PathBuf::from("/"))];
            for v in volumes() {
                roots.push((Icon::Save, file_name(&v), v));
            }
            for (icon, label, p) in roots {
                self.folder_tree(ui, 1, icon, &label, &p);
            }
        }
    }

    fn folder_tree(&mut self, ui: &mut egui::Ui, depth: usize, icon: Icon, label: &str, p: &Path) {
        let open = self.creo.hm.tree_expanded.contains(p);
        let sel = self.creo.browser_sel.as_deref() == Some(p);
        let (r, exp) = Self::paint_row(ui, depth, icon, label, TEXT, false, sel, Some(open));
        let mut act = None;
        let fx = self.creo.fs.clone();
        r.context_menu(|ui| fs_menu(ui, p, None, &fx, &mut act));
        if act.is_some() {
            self.creo.fs_action = act;
            self.creo.hm.tree_cache.clear();
        }
        if exp.is_some_and(|e| e.clicked()) || r.double_clicked() {
            if open {
                self.creo.hm.tree_expanded.remove(p);
                self.creo.hm.tree_cache.remove(p);
            } else {
                self.creo.hm.tree_expanded.insert(p.to_path_buf());
            }
        } else if r.clicked() {
            self.creo.browser_sel = Some(p.to_path_buf());
            self.browser_dir = p.to_path_buf();
            self.open_in(None);
        }
        if open && depth < 24 {
            let kids = self.creo.hm.tree_cache.entry(p.to_path_buf()).or_insert_with(|| subfolders(p)).clone();
            if kids.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(8.0 + (depth + 1) as f32 * 16.0 + 30.0);
                    ui.label(RichText::new("(keine Unterordner)").size(12.0).color(DIM_TEXT));
                });
            }
            for k in kids {
                self.folder_tree(ui, depth + 1, Icon::FolderItem, &file_name(&k), &k);
            }
        }
    }

    fn connect_server(&mut self, addr: &str) {
        if addr.contains("://") {
            match std::process::Command::new("open").arg(addr).spawn() {
                Ok(_) => self.say(format!("Verbindung zu {} wird hergestellt – Anmeldung im Finder-Fenster.", addr), MsgKind::Info),
                Err(e) => self.say(format!("Verbinden fehlgeschlagen: {}", e), MsgKind::Error),
            }
        } else {
            self.say(format!("Der Ordner {} ist nicht erreichbar.", addr), MsgKind::Warning);
        }
    }

    // ---------------- dialogs ----------------

    pub fn home_windows(&mut self, ctx: &egui::Context) {
        self.session_window(ctx);
        self.server_window(ctx);
        self.display_window(ctx);
        self.colors_window(ctx);
        self.settings_window(ctx);
    }

    fn session_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.creo.hm.session_dlg.take() else { return };
        let items = self.creo.hm.session.clone();
        d.checked.resize(items.len(), true);
        let cur = self.displayed_item();
        let (mut close, mut erase, mut open, mut remove) = (false, false, None, None);
        let title = if d.erase { "Nicht angezeigte löschen" } else { "Objekte in Sitzung" };
        let alive = cwin(ctx, "home_session", title, false, pos2(420.0, 160.0), 520.0, |ui| {
            pad(ui, 12.0, |ui| {
                if d.erase {
                    lbl(ui, "Diese Objekte sind in der Sitzung, aber in keinem Fenster angezeigt:");
                } else if let Some(c) = &cur {
                    lbl(ui, &format!("Angezeigt: {}.{}", c.name.to_uppercase(), c.kind.ext()));
                }
                egui::Frame::NONE.fill(Color32::WHITE).stroke(Stroke::new(1.0_f32, BORDER)).show(ui, |ui| {
                    ui.set_min_size(vec2(ui.available_width(), 200.0));
                    egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if items.is_empty() {
                            ui.add_space(8.0);
                            ui.label(RichText::new("   Keine nicht angezeigten Objekte in der Sitzung.").color(LABEL));
                        }
                        for (i, it) in items.iter().enumerate() {
                            let label = format!("{}.{}   —   {}", it.name.to_uppercase(), it.kind.ext(), it.path.parent().map(|p| p.display().to_string()).unwrap_or_default());
                            if d.erase {
                                ui.horizontal(|ui| {
                                    ui.add_space(6.0);
                                    super::creo::creo_check(ui, &mut d.checked[i], &label);
                                });
                            } else {
                                let (r, _) = Self::paint_row(ui, 0, it.kind.icon(), &label, TEXT, false, d.sel == Some(i), None);
                                if r.clicked() {
                                    d.sel = Some(i);
                                }
                                if r.double_clicked() {
                                    open = Some(it.path.clone());
                                }
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if d.erase {
                        if btn(ui, "Alle auswählen", 110.0, 0) {
                            d.checked.iter_mut().for_each(|c| *c = true);
                        }
                        if btn(ui, "Keine", 70.0, 0) {
                            d.checked.iter_mut().for_each(|c| *c = false);
                        }
                    } else {
                        if btn(ui, "Öffnen", 90.0, if d.sel.is_some() { 0 } else { 2 }) {
                            open = d.sel.and_then(|i| items.get(i)).map(|it| it.path.clone());
                        }
                        if btn(ui, "Aus Sitzung löschen", 140.0, if d.sel.is_some() { 0 } else { 2 }) {
                            remove = d.sel;
                        }
                        if btn(ui, "Alle löschen …", 110.0, if items.is_empty() { 2 } else { 0 }) {
                            d.erase = true;
                            d.checked = vec![true; items.len()];
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if btn(ui, if d.erase { "Abbrechen" } else { "Schließen" }, 90.0, 0) {
                            close = true;
                        }
                        if d.erase && btn(ui, "Löschen", 90.0, 1) {
                            erase = true;
                        }
                    });
                });
            });
        });
        if let Some(i) = remove {
            if i < self.creo.hm.session.len() {
                let it = self.creo.hm.session.remove(i);
                self.say(format!("{}.{} aus der Sitzung gelöscht.", it.name.to_uppercase(), it.kind.ext()), MsgKind::Success);
            }
            d.sel = None;
        }
        if erase {
            let checked = d.checked.clone();
            self.erase_session(&checked);
            return;
        }
        if let Some(p) = open {
            self.open_session_item(p);
            return;
        }
        if alive && !close {
            self.creo.hm.session_dlg = Some(d);
        }
    }

    fn server_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.creo.hm.server_dlg.take() else { return };
        let servers = self.creo.hm.servers.clone();
        let (mut close, mut add, mut remove, mut open, mut connect, mut workdir, mut pick) = (false, false, None, None, None, None, false);
        let alive = cwin(ctx, "home_servers", "Serververwaltung", false, pos2(400.0, 150.0), 620.0, |ui| {
            pad(ui, 12.0, |ui| {
                lbl(ui, "Dateiserver und gemeinsame Ordner. Verbundene Server erscheinen im Navigator unter Netzwerk.");
                egui::Frame::NONE.fill(Color32::WHITE).stroke(Stroke::new(1.0_f32, BORDER)).show(ui, |ui| {
                    ui.set_min_size(vec2(ui.available_width(), 170.0));
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.horizontal(|ui| {
                        ui.add_space(30.0);
                        ui.add_sized([150.0, 22.0], egui::Label::new(RichText::new("Name").strong()));
                        ui.add_sized([300.0, 22.0], egui::Label::new(RichText::new("Ort").strong()));
                        ui.label(RichText::new("Status").strong());
                    });
                    if servers.is_empty() {
                        ui.add_space(8.0);
                        ui.label(RichText::new("   Noch kein Server registriert – „Hinzufügen“ wählen.").color(LABEL));
                    }
                    for (i, s) in servers.iter().enumerate() {
                        let online = server_path(&s.addr).is_some();
                        let (r, _) = Self::paint_row(ui, 0, Icon::Server, "", TEXT, false, d.sel == Some(i), None);
                        let p = ui.painter();
                        let y = r.rect.center().y;
                        p.text(pos2(r.rect.left() + 34.0, y), egui::Align2::LEFT_CENTER, &s.name, egui::FontId::proportional(12.5), TEXT);
                        p.text(pos2(r.rect.left() + 186.0, y), egui::Align2::LEFT_CENTER, &s.addr, egui::FontId::proportional(12.5), TEXT);
                        p.text(
                            pos2(r.rect.left() + 490.0, y),
                            egui::Align2::LEFT_CENTER,
                            if online { "Online" } else { "Nicht verbunden" },
                            egui::FontId::proportional(12.5),
                            if online { Color32::from_rgb(20, 130, 50) } else { Color32::from_rgb(170, 110, 0) },
                        );
                        if r.clicked() {
                            d.sel = Some(i);
                        }
                        if r.double_clicked() {
                            open = Some(i);
                        }
                    }
                });
                ui.add_space(4.0);
                let sel = d.sel.filter(|i| *i < servers.len());
                let has = if sel.is_some() { 0 } else { 2 };
                ui.horizontal(|ui| {
                    if btn(ui, "Hinzufügen …", 100.0, 0) {
                        d.adding = true;
                        d.error = None;
                    }
                    if btn(ui, "Verbinden", 90.0, has) {
                        connect = sel;
                    }
                    if btn(ui, "Öffnen", 80.0, has) {
                        open = sel;
                    }
                    if btn(ui, "Als Arbeitsverzeichnis", 160.0, has) {
                        workdir = sel;
                    }
                    if btn(ui, "Entfernen", 90.0, has) {
                        remove = sel;
                    }
                });
                if d.adding {
                    ui.add_space(6.0);
                    super::creo::fieldset(ui, "Server hinzufügen", |ui| {
                        ui.horizontal(|ui| {
                            ui.add_sized([50.0, 24.0], egui::Label::new("Name:"));
                            ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(200.0).hint_text("z. B. Schulserver"));
                        });
                        ui.horizontal(|ui| {
                            ui.add_sized([50.0, 24.0], egui::Label::new("Ort:"));
                            ui.add(egui::TextEdit::singleline(&mut d.addr).desired_width(360.0).hint_text("smb://server/freigabe oder /Pfad/zum/Ordner"));
                            if btn(ui, "Ordner …", 80.0, 0) {
                                pick = true;
                            }
                        });
                        if let Some(e) = &d.error {
                            ui.label(RichText::new(e).color(Color32::from_rgb(190, 30, 24)));
                        }
                        ui.horizontal(|ui| {
                            if btn(ui, "Hinzufügen", 100.0, 1) {
                                add = true;
                            }
                            if btn(ui, "Abbrechen", 90.0, 0) {
                                d.adding = false;
                            }
                        });
                    });
                }
                ui.add_space(4.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if btn(ui, "Schließen", 90.0, 0) {
                        close = true;
                    }
                });
            });
        });
        if add {
            let (name, addr) = (d.name.trim().to_string(), d.addr.trim().to_string());
            if addr.is_empty() {
                d.error = Some("Bitte einen Ort eingeben.".into());
            } else if !addr.contains("://") && server_path(&addr).is_none() {
                d.error = Some("Diesen Ordner gibt es nicht.".into());
            } else {
                let name = if name.is_empty() { addr.trim_end_matches('/').rsplit('/').next().unwrap_or(&addr).to_string() } else { name };
                self.creo.hm.servers.push(Server { name: name.clone(), addr: addr.clone() });
                d.sel = Some(self.creo.hm.servers.len() - 1);
                d.adding = false;
                d.name.clear();
                d.addr.clear();
                self.say(format!("Server {} registriert.", name), MsgKind::Success);
                if addr.contains("://") && server_path(&addr).is_none() {
                    self.connect_server(&addr);
                }
            }
        }
        if let Some(i) = connect {
            let a = servers[i].addr.clone();
            if server_path(&a).is_some() {
                self.say(format!("{} ist bereits verbunden.", servers[i].name), MsgKind::Info);
            } else {
                self.connect_server(&a);
            }
        }
        if let Some(i) = remove {
            self.creo.hm.servers.remove(i);
            d.sel = None;
            self.say(format!("Server {} entfernt.", servers[i].name), MsgKind::Info);
        }
        let reach = |i: usize, app: &mut App| -> Option<PathBuf> {
            let p = server_path(&servers[i].addr);
            if p.is_none() {
                app.say(format!("{} ist nicht verbunden – zuerst „Verbinden“ wählen.", servers[i].name), MsgKind::Warning);
            }
            p
        };
        if let Some(p) = workdir.and_then(|i| reach(i, self)) {
            self.finish_browse(BrowsePurpose::WorkDir, p, self.creo.keep_work_dir);
        }
        if let Some(p) = open.and_then(|i| reach(i, self)) {
            self.browser_dir = p;
            self.open_in(None);
        }
        if pick {
            self.creo.hm.server_dlg = Some(d);
            let h = std::env::var("HOME").map(PathBuf::from).unwrap_or_default();
            self.browse(BrowsePurpose::ServerFolder, h, "");
            return;
        }
        if alive && !close {
            self.creo.hm.server_dlg = Some(d);
        }
    }

    fn display_window(&mut self, ctx: &egui::Context) {
        let Some(mut o) = self.creo.hm.display_dlg.take() else { return };
        let (mut ok, mut cancel, mut reset) = (false, false, false);
        let alive = cwin(ctx, "home_display", "Modelldarstellung", false, pos2(460.0, 150.0), 420.0, |ui| {
            pad(ui, 12.0, |ui| {
                super::creo::fieldset(ui, "Standard-Darstellungsstil", |ui| {
                    for (i, s) in Style::ALL.iter().enumerate() {
                        if radio(ui, o.style == i, &format!("{}   ({})", s.name(), s.shortcut()), true) {
                            o.style = i;
                        }
                    }
                });
                ui.add_space(4.0);
                super::creo::fieldset(ui, "Bezugsanzeige", |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            chk(ui, &mut o.planes, "Bezugsebenen", true);
                            chk(ui, &mut o.axes, "Bezugsachsen", true);
                            chk(ui, &mut o.points, "Bezugspunkte", true);
                        });
                        ui.add_space(30.0);
                        ui.vertical(|ui| {
                            chk(ui, &mut o.csys, "Koordinatensysteme", true);
                            chk(ui, &mut o.curves, "Kurven", true);
                            chk(ui, &mut o.tags, "Bezugsbeschriftungen", true);
                        });
                    });
                });
                ui.add_space(4.0);
                super::creo::fieldset(ui, "Weitere", |ui| {
                    chk(ui, &mut o.spin, "Drehmittelpunkt anzeigen", true);
                    chk(ui, &mut o.transparent, "Modell transparent darstellen", true);
                    chk(ui, &mut o.suppressed, "Unterdrückte KEs im Modellbaum anzeigen", true);
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if btn(ui, "Standard", 90.0, 0) {
                        reset = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if btn(ui, "Abbrechen", 90.0, 0) {
                            cancel = true;
                        }
                        if btn(ui, "OK", 80.0, 1) {
                            ok = true;
                        }
                    });
                });
            });
        });
        if reset {
            o = DisplayOpts::default();
        }
        if ok {
            self.apply_display_opts(o);
            self.say("Modelldarstellung übernommen.", MsgKind::Success);
            return;
        }
        if alive && !cancel {
            self.creo.hm.display_dlg = Some(o);
        }
    }

    fn colors_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.creo.hm.colors_dlg.take() else { return };
        let (mut ok, mut cancel) = (false, false);
        let alive = cwin(ctx, "home_colors", "Systemfarbeffekt", false, pos2(480.0, 160.0), 400.0, |ui| {
            pad(ui, 12.0, |ui| {
                lbl_bold(ui, "Hintergrund des Grafikfensters");
                for (i, n) in ["Standard (Creo-Verlauf)", "Weiss", "Dunkel", "Benutzerdefiniert"].iter().enumerate() {
                    if radio(ui, d.choice == i, n, true) {
                        d.choice = i;
                        if i < 3 {
                            let (t, b) = [Background::Standard, Background::White, Background::Dark][i].colors();
                            d.top = [t.r(), t.g(), t.b()];
                            d.bot = [b.r(), b.g(), b.b()];
                        }
                    }
                }
                ui.add_space(4.0);
                ui.add_enabled_ui(d.choice == 3, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Oben:");
                        ui.color_edit_button_srgb(&mut d.top);
                        ui.add_space(16.0);
                        ui.label("Unten:");
                        ui.color_edit_button_srgb(&mut d.bot);
                    });
                });
                ui.add_space(6.0);
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 70.0), Sense::hover());
                super::dlgkit::gradient(ui.painter(), r, Color32::from_rgb(d.top[0], d.top[1], d.top[2]), Color32::from_rgb(d.bot[0], d.bot[1], d.bot[2]));
                ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if btn(ui, "Abbrechen", 90.0, 0) {
                            cancel = true;
                        }
                        if btn(ui, "OK", 80.0, 1) {
                            ok = true;
                        }
                    });
                });
            });
        });
        let chosen = match d.choice {
            0 => Background::Standard,
            1 => Background::White,
            2 => Background::Dark,
            _ => Background::Custom(d.top, d.bot),
        };
        if ok {
            self.set_background(chosen);
            self.say("Systemfarben übernommen.", MsgKind::Success);
            return;
        }
        if !alive || cancel {
            self.creo.bg = d.orig;
            return;
        }
        // live preview while the dialog is open
        self.creo.bg = chosen;
        self.creo.hm.colors_dlg = Some(d);
    }
}
