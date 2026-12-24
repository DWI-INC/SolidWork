//! Tastenkürzel: every command that can have a key, its default keys and the user's own.
//!
//! The tools read their keys where they always did (`shortcuts`, `pcb_shortcuts`, the sketcher …),
//! as fixed combinations. `translate` runs on the raw input before a frame sees it: a combination
//! the user chose becomes the one the tool listens for, and a default the user took away is
//! dropped. Commands without a key in any tool (`Def::direct`) are queued for `App::run_command`.

use eframe::egui::{self, Event, Key, Modifiers, PointerButton};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// A key with its modifiers. `cmd` is ⌘ on the Mac and Strg elsewhere; `ctrl` is ⌃ on the Mac only.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Chord {
    pub key: Key,
    pub cmd: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

const MAC: bool = cfg!(target_os = "macos");

const fn k(key: Key) -> Chord {
    Chord { key, cmd: false, ctrl: false, alt: false, shift: false }
}
const fn c(key: Key) -> Chord {
    Chord { cmd: true, ..k(key) }
}
const fn s(key: Key) -> Chord {
    Chord { shift: true, ..k(key) }
}
const fn cs(key: Key) -> Chord {
    Chord { shift: true, ..c(key) }
}
const fn ca(key: Key) -> Chord {
    Chord { alt: true, ..c(key) }
}
/// ⌃⌘ on the Mac; elsewhere the two are one key, so Umschalt joins instead.
const fn cc(key: Key) -> Chord {
    Chord { ctrl: MAC, shift: !MAC, ..c(key) }
}

impl Chord {
    pub fn new(key: Key, m: Modifiers) -> Chord {
        Chord { key, cmd: m.command, ctrl: MAC && m.ctrl, alt: m.alt, shift: m.shift }
    }

    pub fn modifiers(self) -> Modifiers {
        Modifiers { alt: self.alt, ctrl: self.ctrl || (!MAC && self.cmd), shift: self.shift, mac_cmd: MAC && self.cmd, command: self.cmd }
    }

    fn function_key(self) -> bool {
        self.key.name().strip_prefix('F').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    }

    /// Types a character (or moves the text cursor) while a text field has the focus.
    pub fn plain(self) -> bool {
        !self.cmd && !self.ctrl && !self.function_key()
    }

    /// A single letter, digit or sign, with or without ⇧ and ⌥.
    pub fn character(self) -> bool {
        let n = self.key.name();
        self.plain() && (n.len() == 1 || self.sign())
    }

    /// Signs sit on another key (and level) of every keyboard layout: ⇧ belongs to typing them.
    fn sign(self) -> bool {
        use Key::*;
        matches!(
            self.key,
            Colon
                | Comma
                | Minus
                | Period
                | Plus
                | Equals
                | Semicolon
                | Backslash
                | Slash
                | Pipe
                | Questionmark
                | Exclamationmark
                | OpenBracket
                | CloseBracket
                | OpenCurlyBracket
                | CloseCurlyBracket
                | Backtick
                | Quote
        )
    }

    /// Whether pressing `hit` means this combination.
    fn is(self, hit: Chord) -> bool {
        self == hit || (self.sign() && !self.shift && hit.shift && Chord { shift: false, ..hit } == self)
    }

    /// Combinations the system or every dialog needs.
    pub fn reserved(self) -> Option<&'static str> {
        let bare = !self.cmd && !self.ctrl && !self.alt;
        match self.key {
            Key::Enter | Key::Escape | Key::Tab if bare => Some("Enter, Esc und Tab gehören den Dialogen"),
            Key::Q | Key::H | Key::M if MAC && self.cmd && !self.ctrl => Some("diese Kombination gehört macOS"),
            _ => None,
        }
    }

    /// As shown in menus: ⇧⌘S, on other systems Strg+Umschalt+S.
    pub fn show(self) -> String {
        let mut t = String::new();
        let mods = if MAC {
            [(self.ctrl, "⌃"), (self.alt, "⌥"), (self.shift, "⇧"), (self.cmd, "⌘")]
        } else {
            [(self.cmd, "Strg+"), (self.alt, "Alt+"), (self.shift, "Umschalt+"), (self.ctrl, "Ctrl+")]
        };
        for (on, sign) in mods {
            if on {
                t.push_str(sign);
            }
        }
        t.push_str(match self.key {
            Key::Backspace => "⌫",
            Key::Delete => "Entf",
            Key::Enter => "Enter",
            Key::Escape => "Esc",
            Key::Space => "Leertaste",
            Key::ArrowUp => "↑",
            Key::ArrowDown => "↓",
            Key::ArrowLeft => "←",
            Key::ArrowRight => "→",
            Key::PageUp => "Bild↑",
            Key::PageDown => "Bild↓",
            Key::Home => "Pos1",
            Key::End => "Ende",
            Key::Insert => "Einfg",
            Key::Minus => "-",
            Key::Quote => "'",
            o => o.symbol_or_name(),
        });
        t
    }

    /// As stored in the settings: Cmd+Shift+S.
    fn text(self) -> String {
        let mut t = String::new();
        for (on, n) in [(self.cmd, "Cmd+"), (self.ctrl, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+")] {
            if on {
                t.push_str(n);
            }
        }
        t + self.key.name()
    }

    fn parse(t: &str) -> Option<Chord> {
        let mut out = k(Key::A);
        let mut rest = t;
        loop {
            let (m, r) = match rest.split_once('+') {
                Some((m, r)) if !r.is_empty() => (m, r),
                _ => break,
            };
            match m {
                "Cmd" => out.cmd = true,
                "Ctrl" => out.ctrl = true,
                "Alt" => out.alt = true,
                "Shift" => out.shift = true,
                _ => return None,
            }
            rest = r;
        }
        out.key = Key::from_name(rest)?;
        Some(out)
    }
}

/// Where a command's keys work, as bits: the same key may mean something else in another tool.
pub mod place {
    pub const MODEL: u16 = 1;
    pub const SKETCH: u16 = 2;
    pub const DRAWING: u16 = 4;
    pub const DRAFT: u16 = 8;
    pub const SCHEMATIC: u16 = 16;
    pub const BOARD: u16 = 32;
    pub const BREADBOARD: u16 = 64;
    /// Idee, Notizbuch and Format
    pub const PAGE: u16 = 128;
    pub const HOME: u16 = 256;
    pub const PRINT: u16 = 512;
    pub const CNC: u16 = 1024;
    /// a feature is being defined or edited (its dashboard is open)
    pub const FEATURE: u16 = 2048;
    pub const ALL: u16 = 4095;
    /// the model and the tools that show it
    pub const PART: u16 = MODEL | FEATURE | PRINT | CNC;
    /// where a feature can be started
    pub const START: u16 = PART & !FEATURE;
    pub const PCB: u16 = SCHEMATIC | BOARD | BREADBOARD;
}
use place::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// a tool listens for the first default key
    Tool,
    /// like `Tool`; belongs to the text field while one is typed into
    Text,
    /// the default always works (dialogs use it as well), more keys can be added
    Fixed,
    /// no tool knows it: carried out by `App::run_command`
    Direct,
    /// `Direct`, again and again while the key is held
    Repeat,
}

pub struct Def {
    pub act: Act,
    /// name in the settings file
    pub id: &'static str,
    pub group: &'static str,
    pub name: &'static str,
    pub place: u16,
    pub keys: &'static [Chord],
    pub kind: Kind,
}

impl Def {
    fn direct(&self) -> bool {
        matches!(self.kind, Kind::Direct | Kind::Repeat)
    }
}

macro_rules! acts {
    ($($group:literal { $($act:ident $id:literal $name:literal $kind:ident ($place:expr) [$($key:expr),*])* })*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
        pub enum Act { $($($act,)*)* }
        pub const DEFS: &[Def] = &[$($(Def { act: Act::$act, id: $id, group: $group, name: $name, place: $place, keys: &[$($key),*], kind: Kind::$kind },)*)*];
    };
}

acts! {
    "Datei und Fenster" {
        New "file.new" "Neu" Tool(ALL) [c(Key::N)]
        Open "file.open" "Öffnen" Tool(ALL & !PCB) [c(Key::O)]
        Save "file.save" "Speichern" Tool(ALL & !HOME) [c(Key::S)]
        SaveAs "file.save_as" "Speichern unter" Tool(ALL & !HOME) [cs(Key::S)]
        Export "file.export" "Exportieren" Tool(PART | SKETCH) [cs(Key::E)]
        NewWindow "window.new" "Neues Fenster" Tool(ALL) [cs(Key::N)]
        CloseWindow "window.close" "Fenster oder Seite schließen" Tool(ALL) [c(Key::W)]
        FullScreen "window.full" "Vollbild ein/aus" Direct(ALL) [cc(Key::F)]
        Settings "app.settings" "Einstellungen" Direct(ALL) [c(Key::Comma)]
        Messages "app.messages" "Meldungsprotokoll" Direct(ALL & !PAGE) []
        Slicer "app.slicer" "3D-Druck (Slicer) öffnen" Direct(MODEL | FEATURE) []
        MachineCams "app.cameras" "Maschinenkameras ein/aus" Direct(ALL) []
        UiBigger "ui.bigger" "Oberfläche vergrößern" Direct(ALL) [c(Key::Plus), c(Key::Equals)]
        UiSmaller "ui.smaller" "Oberfläche verkleinern" Direct(ALL) [c(Key::Minus)]
        UiReset "ui.reset" "Oberfläche in Originalgröße" Direct(ALL) [c(Key::Num0)]
    }
    "Zusammenarbeit" {
        CollabSide "collab.side" "Arbeitsbereich ein-/ausblenden" Direct(ALL) [cs(Key::K)]
        CollabMic "collab.mic" "Mikrofon ein/aus" Direct(ALL) [cs(Key::U)]
        CollabTalk "collab.talk" "Sprechen (Taste halten)" Tool(ALL & !SCHEMATIC) [k(Key::Q)]
    }
    "Bearbeiten" {
        Undo "edit.undo" "Rückgängig" Text(ALL & !HOME) [c(Key::Z)]
        Redo "edit.redo" "Wiederholen" Text(ALL & !HOME) [cs(Key::Z), c(Key::Y)]
        Delete "edit.delete" "Löschen" Text(ALL & !HOME) [k(Key::Backspace), k(Key::Delete)]
        Search "edit.search" "Im Modell suchen" Direct(MODEL | FEATURE) []
        Confirm "edit.confirm" "Bestätigen / KE abschließen" Fixed(ALL) [k(Key::Enter)]
        Cancel "edit.cancel" "Abbrechen / Auswahl aufheben" Fixed(ALL) [k(Key::Escape)]
    }
    "Konstruktionselemente" {
        EditDef "feature.edit" "Definition editieren" Tool(START) [c(Key::E)]
        Regen "feature.regen" "Regenerieren" Tool(PART) [c(Key::G)]
        Sketch "feature.sketch" "Skizze" Tool(START) [k(Key::S)]
        Extrude "feature.extrude" "Profil" Tool(START) [k(Key::X)]
        Round "feature.round" "Rundung" Tool(START) [k(Key::R)]
        Revolve "feature.revolve" "Drehen" Direct(MODEL) [k(Key::D)]
        Sweep "feature.sweep" "Zug-KE" Direct(MODEL) [k(Key::Z)]
        Blend "feature.blend" "Zusammenschluss" Direct(MODEL) [k(Key::V)]
        Hole "feature.hole" "Bohrung" Direct(MODEL) [k(Key::B)]
        Chamfer "feature.chamfer" "Fase" Direct(MODEL) [k(Key::F)]
        Shell "feature.shell" "Schale" Direct(MODEL) [k(Key::H)]
        Draft "feature.draft" "Schräge" Direct(MODEL) [k(Key::N)]
        Rib "feature.rib" "Rippe" Direct(MODEL) [k(Key::L)]
        Pattern "feature.pattern" "Muster" Direct(MODEL) [k(Key::M)]
        Mirror "feature.mirror" "Spiegeln" Direct(MODEL) [k(Key::G)]
        Plane "feature.plane" "Bezugsebene" Direct(MODEL) [k(Key::E)]
        Axis "feature.axis" "Bezugsachse" Direct(MODEL) [k(Key::A)]
        Csys "feature.csys" "Koordinatensystem" Direct(MODEL) [k(Key::K)]
    }
    "Im geöffneten KE" {
        InSketch "in.sketch" "Skizze bearbeiten" Direct(FEATURE) [k(Key::S)]
        InValue "in.value" "Hauptmaß eingeben (Tiefe, Winkel, Radius …)" Direct(FEATURE) [k(Key::W)]
        InFlip "in.flip" "Richtung umkehren" Direct(FEATURE) [k(Key::U)]
        InRemove "in.remove" "Material entfernen" Direct(FEATURE) [k(Key::E)]
        InThin "in.thin" "Dünn" Direct(FEATURE) [k(Key::D)]
        InSurface "in.surface" "Als Fläche" Direct(FEATURE) [k(Key::F)]
        InDepth "in.depth" "Tiefenart wechseln" Direct(FEATURE) [k(Key::T)]
        InSymmetric "in.symmetric" "Symmetrisch" Direct(FEATURE) [k(Key::M)]
        InThrough "in.through" "Durch alle" Direct(FEATURE) [k(Key::A)]
        InAxis "in.axis" "Drehachse wählen" Direct(FEATURE) [k(Key::X)]
        InTurn90 "in.turn90" "Vierteldrehung (90°)" Direct(FEATURE) [k(Key::Num1)]
        InTurn180 "in.turn180" "Halbe Drehung (180°)" Direct(FEATURE) [k(Key::Num2)]
        InTurn360 "in.turn360" "Volle Drehung (360°)" Direct(FEATURE) [k(Key::Num4)]
        InPreview "in.preview" "Vorschau ein/aus" Direct(FEATURE) [k(Key::V)]
    }
    "Ansicht" {
        ViewStd "view.standard" "Standardausrichtung" Tool(PART) [c(Key::D)]
        Fit "view.fit" "Einpassen" Tool(PART | DRAWING) [c(Key::F)]
        ViewFront "view.front" "Ansicht vorne" Direct(PART) [ca(Key::Num1)]
        ViewBack "view.back" "Ansicht hinten" Direct(PART) [ca(Key::Num2)]
        ViewLeft "view.left" "Ansicht links" Direct(PART) [ca(Key::Num3)]
        ViewRight "view.right" "Ansicht rechts" Direct(PART) [ca(Key::Num4)]
        ViewTop "view.top" "Ansicht oben" Direct(PART) [ca(Key::Num5)]
        ViewBottom "view.bottom" "Ansicht unten" Direct(PART) [ca(Key::Num6)]
        ZoomIn "view.zoom_in" "Hineinzoomen" Repeat(PART | SKETCH) [k(Key::Plus)]
        ZoomOut "view.zoom_out" "Herauszoomen" Repeat(PART | SKETCH) [k(Key::Minus)]
        TurnLeft "view.turn_left" "Nach links drehen" Repeat(MODEL | FEATURE) [k(Key::ArrowLeft)]
        TurnRight "view.turn_right" "Nach rechts drehen" Repeat(MODEL | FEATURE) [k(Key::ArrowRight)]
        TurnUp "view.turn_up" "Nach oben drehen" Repeat(MODEL | FEATURE) [k(Key::ArrowUp)]
        TurnDown "view.turn_down" "Nach unten drehen" Repeat(MODEL | FEATURE) [k(Key::ArrowDown)]
        MoveLeft "view.move_left" "Nach links verschieben" Repeat(MODEL | FEATURE | SKETCH) [s(Key::ArrowLeft)]
        MoveRight "view.move_right" "Nach rechts verschieben" Repeat(MODEL | FEATURE | SKETCH) [s(Key::ArrowRight)]
        MoveUp "view.move_up" "Nach oben verschieben" Repeat(MODEL | FEATURE | SKETCH) [s(Key::ArrowUp)]
        MoveDown "view.move_down" "Nach unten verschieben" Repeat(MODEL | FEATURE | SKETCH) [s(Key::ArrowDown)]
        Perspective "view.perspective" "Perspektive ein/aus" Direct(PART) []
    }
    "Darstellung" {
        Style1 "style.1" "Schattierung mit Reflexion" Tool(PART | SKETCH) [c(Key::Num1)]
        Style2 "style.2" "Schattierung mit Kanten" Tool(PART | SKETCH) [c(Key::Num2)]
        Style3 "style.3" "Schattierung" Tool(PART | SKETCH) [c(Key::Num3)]
        Style4 "style.4" "Sichtbare Kanten" Tool(PART | SKETCH) [c(Key::Num4)]
        Style5 "style.5" "Verdeckte Kanten" Tool(PART | SKETCH) [c(Key::Num5)]
        Style6 "style.6" "Drahtmodell" Tool(PART | SKETCH) [c(Key::Num6)]
        ShowPlanes "show.planes" "Bezugsebenen ein/aus" Direct(PART | SKETCH) []
        ShowAxes "show.axes" "Bezugsachsen ein/aus" Direct(PART | SKETCH) []
        ShowPoints "show.points" "Bezugspunkte ein/aus" Direct(PART | SKETCH) []
        ShowCsys "show.csys" "Koordinatensysteme ein/aus" Direct(PART | SKETCH) []
        ShowSpin "show.spin" "Drehmittelpunkt ein/aus" Direct(PART | SKETCH) []
        ShowNav "show.nav" "Navigator ein/aus" Direct(ALL & !PAGE) []
        ShowRibbon "show.ribbon" "Multifunktionsleiste ein/aus" Direct(ALL & !PAGE) []
    }
    "Skizze" {
        SkSelect "sketch.select" "Auswählen" Direct(SKETCH) [k(Key::A)]
        SkLine "sketch.line" "Linienkette" Tool(SKETCH) [k(Key::L)]
        SkRect "sketch.rect" "Ecken-Rechteck" Tool(SKETCH) [k(Key::R)]
        SkCircle "sketch.circle" "Kreis" Direct(SKETCH) [k(Key::K), k(Key::C)]
        SkArc "sketch.arc" "Bogen durch 3 Punkte" Direct(SKETCH) [k(Key::B)]
        SkSpline "sketch.spline" "Spline" Direct(SKETCH) [k(Key::S)]
        SkPoint "sketch.point" "Punkt" Direct(SKETCH) [k(Key::P)]
        SkCenterline "sketch.centerline" "Mittellinie" Direct(SKETCH) [k(Key::M)]
        SkFillet "sketch.fillet" "Verrundung" Direct(SKETCH) [k(Key::V)]
        SkTrim "sketch.trim" "Segment löschen" Direct(SKETCH) [k(Key::T)]
        SkMirror "sketch.mirror" "Spiegeln" Direct(SKETCH) [k(Key::G)]
        SkDimension "sketch.dimension" "Bemaßung" Direct(SKETCH) [k(Key::D)]
        SkEllipse "sketch.ellipse" "Ellipse" Direct(SKETCH) [k(Key::E)]
        SkPolygon "sketch.polygon" "Polygon" Direct(SKETCH) [k(Key::N)]
        SkChamfer "sketch.chamfer" "Fase" Direct(SKETCH) [k(Key::F)]
        SkOffset "sketch.offset" "Versatz" Direct(SKETCH) [k(Key::O)]
        SkConstruction "sketch.construction" "Konstruktion umschalten" Tool(SKETCH) [s(Key::G)]
        SkAll "sketch.all" "Alles auswählen" Tool(SKETCH) [ca(Key::A)]
        SkCut "sketch.cut" "Ausschneiden" Text(SKETCH) [c(Key::X)]
        SkCopy "sketch.copy" "Kopieren" Text(SKETCH) [c(Key::C)]
        SkPaste "sketch.paste" "Einfügen" Text(SKETCH) [c(Key::V)]
    }
    "2D-Konstruktion" {
        D2All "draft.all" "Alles auswählen" Text(DRAFT) [c(Key::A)]
        D2Osnap "draft.osnap" "Objektfang" Tool(DRAFT) [k(Key::F3)]
        D2Grid "draft.grid" "Raster" Tool(DRAFT) [k(Key::F7)]
        D2Ortho "draft.ortho" "Ortho" Tool(DRAFT) [k(Key::F8)]
        D2Snap "draft.snap" "Rasterfang" Tool(DRAFT) [k(Key::F9)]
        D2Polar "draft.polar" "Polare Spur" Tool(DRAFT) [k(Key::F10)]
        D2Dyn "draft.dyn" "Dynamische Eingabe" Tool(DRAFT) [k(Key::F12)]
    }
    "Leiterplatte" {
        PcbRotate "pcb.rotate" "Drehen" Tool(PCB) [k(Key::R)]
        PcbProps "pcb.props" "Eigenschaften" Tool(SCHEMATIC | BOARD) [k(Key::E)]
        PcbWire "pcb.wire" "Leitung / Kabel" Tool(SCHEMATIC | BREADBOARD) [k(Key::W)]
        PcbMirror "pcb.mirror" "Schaltplan: spiegeln" Tool(SCHEMATIC) [k(Key::X), k(Key::Y)]
        PcbLabel "pcb.label" "Schaltplan: Label" Tool(SCHEMATIC) [k(Key::L)]
        PcbPower "pcb.power" "Schaltplan: Versorgung" Tool(SCHEMATIC) [k(Key::P)]
        PcbNc "pcb.nc" "Schaltplan: nicht verbunden" Tool(SCHEMATIC) [k(Key::Q)]
        PcbBus "pcb.bus" "Schaltplan: Bus" Tool(SCHEMATIC) [k(Key::B)]
        PcbPlace "pcb.place" "Schaltplan: Symbol platzieren" Tool(SCHEMATIC) [k(Key::A)]
        PcbUpdate "pcb.update" "Schaltplan: Platine aktualisieren" Tool(SCHEMATIC) [k(Key::F8)]
        PcbFlip "pcb.flip" "Platine: auf andere Seite" Tool(BOARD) [k(Key::F)]
        PcbRoute "pcb.route" "Platine: Leiterbahn" Tool(BOARD) [k(Key::X)]
        PcbVia "pcb.via" "Platine: Durchkontaktierung" Tool(BOARD) [k(Key::V)]
        PcbFill "pcb.fill" "Platine: Flächen füllen" Tool(BOARD) [k(Key::B)]
        PcbCorner "pcb.corner" "Platine: Knickrichtung wechseln" Tool(BOARD) [k(Key::Slash)]
        PcbFront "pcb.front" "Platine: Lage oben" Tool(BOARD) [k(Key::PageUp)]
        PcbBack "pcb.back" "Platine: Lage unten" Tool(BOARD) [k(Key::PageDown)]
        BbProbe "breadboard.probe" "Steckbrett: messen" Tool(BREADBOARD) [k(Key::M)]
        BbRun "breadboard.run" "Steckbrett: Simulation an/aus" Tool(BREADBOARD) [k(Key::Space)]
    }
    "Fertigung" {
        LayerUp "print.layer_up" "3D-Druck: Schicht höher" Tool(PRINT) [k(Key::ArrowUp)]
        LayerDown "print.layer_down" "3D-Druck: Schicht tiefer" Tool(PRINT) [k(Key::ArrowDown)]
        MoveBack "print.move_back" "3D-Druck: Bewegung zurück" Tool(PRINT) [k(Key::ArrowLeft)]
        MoveNext "print.move_next" "3D-Druck: Bewegung vor" Tool(PRINT) [k(Key::ArrowRight)]
        CncPlay "cnc.play" "CNC: Simulation abspielen" Tool(CNC) [k(Key::Space)]
    }
}

impl Act {
    pub fn def(self) -> &'static Def {
        &DEFS[self as usize]
    }
    pub fn from_id(id: &str) -> Option<Act> {
        DEFS.iter().find(|d| d.id == id).map(|d| d.act)
    }
}

/// The keys the user changed, by command name; everything else has its defaults.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(from = "BTreeMap<String, Vec<String>>", into = "BTreeMap<String, Vec<String>>")]
pub struct Keymap {
    own: HashMap<Act, Vec<Chord>>,
}

impl From<BTreeMap<String, Vec<String>>> for Keymap {
    /// Commands and keys this version does not know are left out.
    fn from(m: BTreeMap<String, Vec<String>>) -> Self {
        let mut out = Keymap::default();
        for (id, keys) in m {
            if let Some(a) = Act::from_id(&id) {
                out.set(a, keys.iter().filter_map(|t| Chord::parse(t)).filter(|c| c.reserved().is_none() || a.def().keys.contains(c)).collect());
            }
        }
        out
    }
}

impl From<Keymap> for BTreeMap<String, Vec<String>> {
    fn from(m: Keymap) -> Self {
        m.own.iter().map(|(a, keys)| (a.def().id.to_string(), keys.iter().map(|c| c.text()).collect())).collect()
    }
}

/// The state of the window a key press meets.
#[derive(Clone, Copy, Debug, Default)]
pub struct Situation {
    pub place: u16,
    /// some widget has the keyboard: single keys are typed into it
    pub focus: bool,
    /// ⌘Z, ⌘C, ⌫ … belong to a text field
    pub typing: bool,
}

/// Keys held down now, and what a held key was turned into.
#[derive(Default)]
pub struct Held {
    down: HashSet<Key>,
    became: HashMap<Key, Key>,
}

impl Keymap {
    pub fn keys(&self, a: Act) -> &[Chord] {
        self.own.get(&a).map(|v| v.as_slice()).unwrap_or(a.def().keys)
    }

    pub fn changed(&self, a: Act) -> bool {
        self.own.contains_key(&a)
    }

    pub fn count_changed(&self) -> usize {
        self.own.len()
    }

    pub fn reset(&mut self, a: Act) {
        self.own.remove(&a);
    }

    fn set(&mut self, a: Act, mut keys: Vec<Chord>) {
        let d = a.def();
        if d.kind == Kind::Fixed {
            keys.retain(|c| !d.keys.contains(c));
            keys.splice(0..0, d.keys.iter().copied());
        }
        let mut seen = HashSet::new();
        keys.retain(|c| seen.insert(*c));
        keys.truncate(2);
        if keys == d.keys {
            self.own.remove(&a);
        } else {
            self.own.insert(a, keys);
        }
    }

    /// Puts `ch` in the first (0) or second (1) place of `a`, or empties that place.
    pub fn assign(&mut self, a: Act, slot: usize, ch: Option<Chord>) {
        let mut keys = self.keys(a).to_vec();
        match ch {
            Some(ch) if slot < keys.len() => keys[slot] = ch,
            Some(ch) => keys.push(ch),
            None if slot < keys.len() => drop(keys.remove(slot)),
            None => {}
        }
        self.set(a, keys);
    }

    /// Another command that has `ch` in a tool where `a` works too.
    pub fn conflict(&self, a: Act, ch: Chord) -> Option<Act> {
        DEFS.iter().filter(|d| d.act != a && d.place & a.def().place != 0).find(|d| self.keys(d.act).iter().any(|c| c.is(ch) || ch.is(*c))).map(|d| d.act)
    }

    /// Takes `ch` away from every command that would answer to it besides `a`.
    pub fn free(&mut self, a: Act, ch: Chord) {
        while let Some(o) = self.conflict(a, ch) {
            let before = self.keys(o).len();
            let left = self.keys(o).iter().copied().filter(|c| !c.is(ch) && !ch.is(*c)).collect();
            self.set(o, left);
            if self.keys(o).len() == before {
                break;
            }
        }
    }

    /// The first key of `a` for menus and tips ("" when it has none).
    pub fn hint(&self, a: Act) -> String {
        self.keys(a).first().map(|c| c.show()).unwrap_or_default()
    }

    fn heard(d: &Def, ch: Chord, at: Situation) -> bool {
        d.place & at.place != 0 && !(ch.plain() && at.focus) && !(d.kind == Kind::Text && at.typing)
    }

    fn find(&self, ch: Chord, at: Situation) -> Option<Act> {
        DEFS.iter().find(|d| Self::heard(d, ch, at) && self.keys(d.act).iter().any(|c| c.is(ch))).map(|d| d.act)
    }

    /// `ch` was the key of a command that has another one now. The tools do not look at every
    /// modifier (⌥⌘S saves as well), so those variants count too.
    fn taken_away(&self, ch: Chord, at: Situation) -> bool {
        self.own.keys().map(|a| a.def()).any(|d| d.kind != Kind::Fixed && Self::heard(d, ch, at) && d.keys.iter().any(|c| c.key == ch.key && c.cmd == ch.cmd))
    }

    /// Rewrites the key and side button events of a frame; commands to run go to `queue`.
    pub fn translate(&self, raw: &mut egui::RawInput, at: Situation, opt: &KeyOptions, held: &mut Held, queue: &mut Vec<Act>) {
        if !raw.focused {
            *held = Held::default();
        }
        let mut out = Vec::with_capacity(raw.events.len());
        let mut frame_mods = None;
        // the character a consumed key would type comes right after it
        let mut mute = false;
        let press = |out: &mut Vec<Event>, ch: Chord, pressed: bool| out.push(Event::Key { key: ch.key, physical_key: None, pressed, repeat: false, modifiers: ch.modifiers() });
        for e in std::mem::take(&mut raw.events) {
            let (ch, again) = match &e {
                Event::Key { key, pressed: false, modifiers, .. } => {
                    held.down.remove(key);
                    match held.became.remove(key) {
                        Some(t) => out.push(Event::Key { key: t, physical_key: None, pressed: false, repeat: false, modifiers: *modifiers }),
                        None => out.push(e),
                    }
                    continue;
                }
                Event::Key { key, modifiers, .. } => (opt.chord(*key, *modifiers), !held.down.insert(*key)),
                // the window layer turns ⌘X, ⌘C and ⌘V into these
                Event::Cut => (c(Key::X), false),
                Event::Copy => (c(Key::C), false),
                Event::Paste(_) => (c(Key::V), false),
                Event::PointerButton { button: b @ (PointerButton::Extra1 | PointerButton::Extra2), pressed, .. } => {
                    let act = if *b == PointerButton::Extra1 { opt.side_back } else { opt.side_forward };
                    match act.filter(|a| a.def().place & at.place != 0) {
                        Some(a) if *pressed => {
                            if a.def().direct() {
                                queue.push(a);
                            } else {
                                let t = a.def().keys[0];
                                press(&mut out, t, true);
                                press(&mut out, t, false);
                                frame_mods = Some(t.modifiers());
                            }
                        }
                        Some(_) => {}
                        None => out.push(e),
                    }
                    continue;
                }
                Event::Text(_) if mute => continue,
                _ => {
                    out.push(e);
                    continue;
                }
            };
            mute = false;
            let clip = !matches!(e, Event::Key { .. });
            let found = self.find(ch, at);
            if !opt.single_keys && ch.character() && !at.focus && (found.is_some() || self.taken_away(ch, at)) {
                mute = true;
                continue;
            }
            match found {
                Some(a) if a.def().direct() => {
                    mute = true;
                    if !again || a.def().kind == Kind::Repeat {
                        queue.push(a);
                    }
                }
                Some(a) => {
                    let d = a.def();
                    // one of its defaults: the tool knows it, except ⌘Y (only some tools do)
                    let t = if a != Act::Redo && d.keys.iter().any(|c| c.is(ch)) { ch } else { d.keys[0] };
                    if clip {
                        if t == ch {
                            out.push(e);
                        }
                        // the sketcher listens for the keys, which the window layer swallowed
                        press(&mut out, t, true);
                        press(&mut out, t, false);
                        frame_mods = Some(t.modifiers());
                    } else if t == ch && !opt.swaps(&e) {
                        out.push(e);
                    } else {
                        mute = true;
                        press(&mut out, t, true);
                        frame_mods = Some(t.modifiers());
                        if t.key != ch.key {
                            held.became.insert(ch.key, t.key);
                        }
                    }
                }
                None if self.taken_away(ch, at) => mute = true,
                None if opt.swaps(&e) => {
                    // text fields know ⌘A, ⌘←, …; ⌘X, ⌘C and ⌘V reach them as events of their own
                    mute = true;
                    match ch.key {
                        Key::X if !ch.alt && !ch.shift => out.push(Event::Cut),
                        Key::C if !ch.alt && !ch.shift => out.push(Event::Copy),
                        Key::V if !ch.alt && !ch.shift => queue.push(Act::SkPaste),
                        _ => {
                            press(&mut out, ch, true);
                            frame_mods = Some(ch.modifiers());
                        }
                    }
                }
                None => out.push(e),
            }
        }
        raw.events = out;
        if let Some(m) = frame_mods {
            raw.modifiers = m;
        }
    }
}

impl Keymap {
    /// Runs `a` for something other than a key: queued, or as the key its tool listens for.
    pub fn ask(&self, a: Act, at: Situation, raw: &mut egui::RawInput, queue: &mut Vec<Act>) {
        let d = a.def();
        if d.place & at.place == 0 {
            return;
        }
        if d.direct() {
            queue.push(a);
        } else {
            let t = d.keys[0];
            for pressed in [true, false] {
                raw.events.push(Event::Key { key: t.key, physical_key: None, pressed, repeat: false, modifiers: t.modifiers() });
            }
            raw.modifiers = t.modifiers();
        }
    }
}

/// Keyboard and side button options besides the keys themselves.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct KeyOptions {
    /// ⌃ counts as ⌘ (habit from Windows; Mac only)
    pub ctrl_is_cmd: bool,
    /// commands on a single letter, digit or sign (R, X, S …)
    pub single_keys: bool,
    pub side_back: Option<Act>,
    pub side_forward: Option<Act>,
}

impl Default for KeyOptions {
    fn default() -> Self {
        KeyOptions { ctrl_is_cmd: false, single_keys: true, side_back: Some(Act::Undo), side_forward: Some(Act::Redo) }
    }
}

impl KeyOptions {
    pub fn chord(&self, key: Key, m: Modifiers) -> Chord {
        let mut ch = Chord::new(key, m);
        if self.ctrl_is_cmd && ch.ctrl && !ch.cmd {
            (ch.ctrl, ch.cmd) = (false, true);
        }
        ch
    }
    /// ⌃ in this event stands for ⌘.
    fn swaps(&self, e: &Event) -> bool {
        MAC && self.ctrl_is_cmd && matches!(e, Event::Key { modifiers, .. } if modifiers.ctrl && !modifiers.command)
    }
}

/// The key press in these events, for the settings page that asks for a new combination.
pub fn pressed(events: &[Event]) -> Option<Chord> {
    events.iter().find_map(|e| match e {
        Event::Key { key, pressed: true, modifiers, .. } => Some(Chord::new(*key, *modifiers)),
        Event::Cut => Some(c(Key::X)),
        Event::Copy => Some(c(Key::C)),
        Event::Paste(_) => Some(c(Key::V)),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(place: u16) -> Situation {
        Situation { place, ..Default::default() }
    }

    fn key(ch: Chord, pressed: bool) -> Event {
        Event::Key { key: ch.key, physical_key: None, pressed, repeat: false, modifiers: ch.modifiers() }
    }

    /// The combinations the tools see, and the queued commands.
    fn run(m: &Keymap, at: Situation, opt: &KeyOptions, events: Vec<Event>) -> (Vec<Chord>, Vec<Act>, egui::RawInput) {
        let mut raw = egui::RawInput { events, focused: true, ..Default::default() };
        let mut q = vec![];
        m.translate(&mut raw, at, opt, &mut Held::default(), &mut q);
        let seen = raw.events.iter().filter_map(|e| if let Event::Key { key, pressed: true, modifiers, .. } = e { Some(Chord::new(*key, *modifiers)) } else { None }).collect();
        (seen, q, raw)
    }

    #[test]
    fn table_is_sound() {
        let m = Keymap::default();
        let mut ids = HashSet::new();
        for (i, d) in DEFS.iter().enumerate() {
            assert_eq!(d.act as usize, i);
            assert!(ids.insert(d.id), "{} twice", d.id);
            assert!(d.direct() || !d.keys.is_empty(), "{}: no tool key", d.id);
            assert!(d.keys.len() <= 2, "{}", d.id);
            for c in d.keys {
                assert_eq!(m.conflict(d.act, *c), None, "{} {}", d.id, c.show());
                assert_eq!(Chord::parse(&c.text()), Some(*c));
            }
        }
    }

    #[test]
    fn defaults_pass_unchanged() {
        let o = KeyOptions::default();
        for d in DEFS.iter().filter(|d| !d.direct() && d.act != Act::Redo) {
            for place in (0..12).map(|b| 1 << b).filter(|b| d.place & b != 0) {
                for ch in d.keys {
                    let (seen, q, _) = run(&Keymap::default(), at(place), &o, vec![key(*ch, true)]);
                    assert_eq!((seen, q), (vec![*ch], vec![]), "{}", d.id);
                }
            }
        }
        // ⌘Y repeats everywhere, also where only ⇧⌘Z is known
        assert_eq!(run(&Keymap::default(), at(MODEL), &o, vec![key(c(Key::Y), true)]).0, vec![cs(Key::Z)]);
    }

    #[test]
    fn own_key_replaces_the_default() {
        let mut m = Keymap::default();
        m.assign(Act::Save, 0, Some(k(Key::F2)));
        let o = KeyOptions::default();
        let (seen, _, raw) = run(&m, at(MODEL), &o, vec![key(k(Key::F2), true)]);
        assert_eq!(seen, vec![c(Key::S)]);
        assert!(raw.modifiers.command && !raw.modifiers.shift);
        // the old key is dead, also with ⌥; ⇧⌘S still saves under a new name
        assert!(run(&m, at(MODEL), &o, vec![key(c(Key::S), true)]).0.is_empty());
        assert!(run(&m, at(MODEL), &o, vec![key(ca(Key::S), true)]).0.is_empty());
        assert_eq!(run(&m, at(MODEL), &o, vec![key(cs(Key::S), true)]).0, vec![cs(Key::S)]);
        // S alone is the sketch command and stays
        assert_eq!(run(&m, at(MODEL), &o, vec![key(k(Key::S), true)]).0, vec![k(Key::S)]);
    }

    #[test]
    fn release_follows_the_press() {
        let mut m = Keymap::default();
        m.assign(Act::Round, 0, Some(k(Key::F)));
        let (mut held, mut q) = (Held::default(), vec![]);
        let mut raw = egui::RawInput { events: vec![key(k(Key::F), true), Event::Text("f".into())], focused: true, ..Default::default() };
        m.translate(&mut raw, at(MODEL), &KeyOptions::default(), &mut held, &mut q);
        assert_eq!(raw.events, vec![key(k(Key::R), true)]);
        raw.events = vec![key(k(Key::F), false)];
        m.translate(&mut raw, at(MODEL), &KeyOptions::default(), &mut held, &mut q);
        assert_eq!(raw.events, vec![key(k(Key::R), false)]);
    }

    #[test]
    fn typing_keeps_the_text_keys() {
        let mut m = Keymap::default();
        m.assign(Act::Undo, 0, Some(k(Key::F4)));
        m.assign(Act::Round, 0, Some(k(Key::T)));
        let o = KeyOptions::default();
        let typing = Situation { place: MODEL, focus: true, typing: true };
        for ch in [c(Key::Z), k(Key::T), k(Key::R), k(Key::Backspace), k(Key::ArrowLeft)] {
            let (seen, q, _) = run(&m, typing, &o, vec![key(ch, true)]);
            assert_eq!((seen, q), (vec![ch], vec![]));
        }
        // the 2D command line has the keyboard all the time, undo still works there
        let line = Situation { place: DRAFT, focus: true, typing: false };
        assert_eq!(run(&m, line, &o, vec![key(k(Key::F4), true)]).0, vec![c(Key::Z)]);
    }

    #[test]
    fn same_key_per_tool() {
        let m = Keymap::default();
        assert_eq!(m.conflict(Act::Round, k(Key::R)), None);
        assert_eq!(m.conflict(Act::Round, k(Key::X)), Some(Act::Extrude));
        let mut m = m;
        m.free(Act::Round, k(Key::X));
        m.assign(Act::Round, 1, Some(k(Key::X)));
        assert!(m.keys(Act::Extrude).is_empty());
        let o = KeyOptions::default();
        assert_eq!(run(&m, at(MODEL), &o, vec![key(k(Key::X), true)]).0, vec![k(Key::R)]);
        // the board keeps its X
        assert_eq!(run(&m, at(BOARD), &o, vec![key(k(Key::X), true)]).0, vec![k(Key::X)]);
    }

    #[test]
    fn fixed_keys_stay() {
        let mut m = Keymap::default();
        m.assign(Act::Confirm, 0, Some(k(Key::F5)));
        assert_eq!(m.keys(Act::Confirm), [k(Key::Enter), k(Key::F5)]);
        m.assign(Act::Confirm, 0, None);
        assert_eq!(m.keys(Act::Confirm)[0], k(Key::Enter));
        assert!(k(Key::Enter).reserved().is_some());
    }

    #[test]
    fn copy_reaches_the_sketcher() {
        let o = KeyOptions::default();
        let (seen, _, raw) = run(&Keymap::default(), at(SKETCH), &o, vec![Event::Copy]);
        assert_eq!(seen, vec![c(Key::C)]);
        assert!(raw.modifiers.command && raw.events.contains(&Event::Copy));
        let typing = Situation { place: SKETCH, focus: true, typing: true };
        assert_eq!(run(&Keymap::default(), typing, &o, vec![Event::Copy]).2.events, vec![Event::Copy]);
    }

    #[test]
    fn side_buttons_and_options() {
        let b = |button| Event::PointerButton { pos: Default::default(), button, pressed: true, modifiers: Modifiers::NONE };
        let mut o = KeyOptions::default();
        assert_eq!(run(&Keymap::default(), at(MODEL), &o, vec![b(PointerButton::Extra1)]).0, vec![c(Key::Z)]);
        o.side_back = Some(Act::ViewFront);
        assert_eq!(run(&Keymap::default(), at(MODEL), &o, vec![b(PointerButton::Extra1)]).1, vec![Act::ViewFront]);
        o.single_keys = false;
        assert!(run(&Keymap::default(), at(MODEL), &o, vec![key(k(Key::R), true)]).0.is_empty());
        assert_eq!(run(&Keymap::default(), at(MODEL), &o, vec![key(k(Key::F3), true)]).0, vec![k(Key::F3)]);
        if MAC {
            o.ctrl_is_cmd = true;
            let e = Event::Key { key: Key::S, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::CTRL };
            assert_eq!(run(&Keymap::default(), at(MODEL), &o, vec![e]).0, vec![c(Key::S)]);
        }
    }

    #[test]
    fn saved_and_read_again() {
        let mut m = Keymap::default();
        m.assign(Act::Save, 1, Some(cs(Key::Plus)));
        m.assign(Act::Extrude, 0, None);
        let t = serde_json::to_string(&m).unwrap();
        assert_eq!(t, r#"{"feature.extrude":[],"file.save":["Cmd+S","Cmd+Shift+Plus"]}"#);
        assert_eq!(serde_json::from_str::<Keymap>(&t).unwrap(), m);
        // unknown commands and keys do not spoil the rest; a default again is no change
        let m: Keymap = serde_json::from_str(r#"{"x.y":["A"],"file.save":["Cmd+S"],"file.open":["Quatsch","F6"]}"#).unwrap();
        assert_eq!((m.count_changed(), m.keys(Act::Open)), (1, &[k(Key::F6)][..]));
    }
}
