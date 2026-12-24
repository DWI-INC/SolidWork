# Changelog

## Unreleased (on release/1.4.0-beta.1, uncommitted)

### Added
* Zusammenarbeit (`collab`, `app::collab`): several people work on one project at the same time over the
  local network, each in a SolidWork of their own. Host from the window or with `solidwork --serve`,
  roles and responsibilities, locks, conflicts, tasks, chat, speech, annotations, reviews, versions and
  branches. No internet, cloud or account. See docs/COLLABORATION.md.
* Maschinenkameras (`machcam`, `app::machinecam`, `app::camwizard`): live pictures of printers and machines
  as tiles, main picture or full screen, with a setup in five steps. MJPEG, single pictures, RTSP(S) with H.264/H.265,
  USB, and the interfaces of Moonraker, OctoPrint, Artillery M1 Pro and Bambu Lab (the last ones not tried
  on a machine yet). Passwords are kept in the system's keychain. See docs/MACHINE_CAMERAS.md.
* Default keys for the features that had none: D Drehen, Z Zug-KE, V Verbund, B Bohrung, F Fase,
  H Schale, N Schräge, L Rippe, M Muster, G Spiegeln, E Ebene, A Achse, K Koordinatensystem (beside
  S Skizze, X Profil, R Rundung). Tooltips and menus show them; all can be changed in Einstellungen.
* Keys inside an open feature (`app::featkeys`): S sketch, W type the main value, U flip, E remove
  material, D thin, F surface, T next depth type, M symmetric, A through all, V preview, and in
  Drehen X axis, 1 / 2 / 4 for 90° / 180° / 360°.
* Sketch tools start with one letter as in AutoCAD: K or C circle, B arc, S spline, E ellipse,
  N polygon, P point, M centerline, V fillet, F chamfer, T trim, G mirror, O offset, D dimension,
  A select (beside L line and R rectangle). The 2D-Konstruktion knows the short forms of German
  AutoCAD (K, B, RE, KO, SU, AB …); B, RE and SU no longer mean block, regen and subtract.
* STEP files open as exact solids: the faces are sewn into a B-rep body (`brep::heal`; gaps up to
  0.01 mm are closed, wrongly turned faces turned), so holes, rounds and shells after an import work
  on the true geometry. Where a file does not close, the message names the place and the part comes
  in as a mesh as before. Inner voids of a solid are read now.
* STEP files with several solids open as exact solids too, also when they touch (a chip on its board).
  A hole goes through every solid it meets and leaves the walls between them; material that is added
  joins the solids it touches. The message says how many solids there are.
* Rounds that meet in a corner stay exact (`brep::blendnet`): ball corners, mitres and tangent chains
  come out as true spheres, cylinders and tori, and what follows (holes, shells, STEP) goes on with
  them. Rounds round a corner are mitred without "Feine Rundungen", which now only sets how
  fine they are drawn.
* App-Design (Einstellungen ▸ Darstellung): besides „Original“ there is „Rot“, which shows the green
  File tab, accents, highlights and icons in red. Either can be made the standard SolidWork starts
  with. Green with a meaning (in Ordnung, Y axis, selected geometry, circuit boards) stays green.
* One look for every window that pops up (`app::dlgkit::Dlg`): the same title bar with ✕, frame,
  margins, controls and last row of buttons; Esc closes the one opened or clicked last. Panels of
  the dashboards share it. Questions (speichern, ersetzen, verwerfen) are asked in the app instead
  of in a window of the system (`app::question`). Check boxes, option buttons, lists and sliders
  look the same everywhere. The pin list of the Symbol-Editor shows more than two rows.
* Einstellungen: pages for Tastenkürzel, Maus, Trackpad and Tastatur in place of the read-only
  table. Every command has up to two keys (`app::keymap`, translated in `raw_input_hook`, so the
  tools keep listening for their defaults); features, sketch tools, standard views, view steps and
  display switches can get keys for the first time. Buttons, wheel and two-finger scrolling are
  assigned per modifier, with presets, speeds and directions, and read in one place for all views
  (`app::navinput`). Menus and tips show the keys as they are set.

### Fixed
* Two rounds that meet in a mitre are two faces with an edge between them, also where they start
  tangent to their common face.
* A cut across a flat face with a round edge (a slot through a boss or a bore) runs on the exact body
  now; it used to fall back to the polygon kernel without a word.
* The Einstellungen window opens on every screen (it was drawn on the Startseite only).
* ⌘C, ⌘X and ⌘V reach the sketcher: the window layer had turned them into clipboard events.
* ⇧ + two fingers moves the view in both directions, not only sideways.
* Zeichnungseigenschaften keep what is typed until OK (title block values were lost).
* Öffnen, Speichern unter and Bild on an Idee page show their file window.
* Switching between tools: a tab or tool change is drawn complete at once (no frame with the old
  camera or ribbon height), Formenbau has its own view, coming back to a tool keeps its zoom, the
  Platine and 2D ribbons no longer grey out on opening, slicing and toolpath jobs go on in the
  background, and a file opened from inside a tool is fitted (`app::appswitch`).
* ⌘Q no longer quits without asking; a new 2D-Konstruktion asks about unsaved changes of one
  that is loaded behind another tab.
* Face and edge references now record their owning feature. A child whose parent face was
  suppressed, deleted or failed reports "Referenz fehlt" instead of silently re-attaching to
  the nearest parallel face of another feature; a moved parent face is found by owner
  (`tests/reference_owners.rs`). References in older files get their owners when the part is
  opened (`regen::anchor_references`, app and MCP `open_model`).
* `tests/export_formats.rs` and `tests/flex_direct.rs` use per-process temp directories (they
  failed when two test runs overlapped).
* References to cylindrical/conical faces are found through their owning feature: a cosmetic
  thread, a simulation constraint or an assembly constraint on a cylinder no longer loses its
  face when the diameter changes (`Topology::match_surface_ref`).
* "To Selected" end references (extrude `to_ref`, hole `depth_ref`) count as parents of the
  feature (`FeatureKind::references`).
* A shell on a part with a feature flush over an edge (e.g. a boss overhanging the bottom) made
  the polygon boolean grow without bound and filled all memory. The BSP build now always
  terminates, and such shells are built from convex wall pieces where a plane offset cannot
  separate a corner (`builders::shell_walls`, `tests/shell_walls.rs`,
  `tests/shell_options.rs::overhanging_boss_shells_without_a_hang`). Draft reports corners where
  the tilted faces do not meet in one point instead of building a broken solid.
* Text parameters (e.g. a quoted BENENNUNG) no longer produce evaluation errors.
* Faces of extrusions and revolves keep their identity by generating sketch entity, so two
  faces of one feature with the same normal stay distinct after dimension changes
  (`tests/topological_naming.rs`).

### Added
* Schale and Formschräge are computed on the exact body where it has one: inner walls are true
  offset surfaces, a drafted bore rim a true ellipse, and the features after them keep working
  exactly (`kernel::brep::offset`, `tests/exact_shell_draft.rs`).
* `tools/kernel_loc.py` counts the kernel's productive lines (reachable from the shipped programs);
  status and plan in `docs/KERNEL_STATUS.md`.
* Anwendungen ▸ *Belastungstest*: 22 materials (metal, plastic, other) with their usual safety
  factor, support and load, coloured stresses with the hottest spot marked, and a verdict. Then,
  if wanted, material that carries nothing is removed step by step within the permitted stress
  and deformation; the shape opens as a new part or is saved as STL (`apps::stresstest`,
  `tests/stresstest.rs`).
* Anwendungen ▸ *Automatisch optimieren*: topology optimisation with one click. Tests the part,
  searches the lightest shape that keeps the safety factor (and a deformation of at most twice
  the old one or 1/1000 of the size), finds symmetry by itself and checks the result on a mesh
  of half the cell size (`apps::stresstest::auto`).
* Optimising respects how the part is made (`apps::making`): a smallest thickness, and for 3D
  printing no overhangs that need support. The best side to stand on is found automatically or
  chosen; the finished surface is measured (thinnest strut, overhang as the slicer sees it).
* Optimised shapes get a smooth surface (`apps::smoothshape`): flat faces, bores and edges of the
  part stay exact, only the cuts inside are free-form. The strength check runs on this shape.
* Opened STL/OBJ files: a curved area is one smooth face instead of one face per triangle.
* Datei ▸ Neu ▸ *Format*: an own drawing border and title block (`.swfrm`) with fields that the
  drawing fills in, chosen as "Blattrahmen". The drawing keeps a copy (`app::formatedit`).
* Datei ▸ Neu ▸ *Notizbuch*: pages with sketches, pictures and typed notes, and parameters that
  parts take over (`.swnote`, `app::idea::notebook`).
* Right-click menu in the sketcher (tools with Mittellinie first, and what fits the picked
  line, circle or dimension), while Profil or Drehen is defined, and on the empty background.
* Drehen starts with the Mittellinie tool and goes on with the contour on one side of it; a
  dashed mirror image shows the other side, and an open contour is led to the axis and closed
  (`Sketch::closed_to_axis`). Another centerline can be made the axis.
* Datei ▸ Neu: *Slicer (3D-Druck)*, *CNC-Fräsen* (open model, file or empty part) and *Platine*.
* Several windows: a new model or an opened file gets a window of its own (the empty
  Startseite takes the first), and a file that is already open brings its window to the front
  (`app::openfiles`); Datei ▸ Neues Fenster (⇧⌘N) opens an empty one. Each window is its own
  process (`app::windows`). Settings moved to `settings.json`, merged between windows
  (`app::prefs`).
* Closing a window always asks first, about each unsaved piece of work.
* **Breadboard simulator** (Leiterplatte ▸ Editor ▸ *Breadboard*): a solderless breadboard in
  3D with the real contact layout – 830 or 400 contacts, 2.54 mm pitch, rows a–e / f–j per
  column, 7.62 mm centre channel, + and − rails top and bottom (optionally split), rail holes in
  groups of five. Parts are plugged into the holes in the 3D view: resistors (colour bands),
  LEDs, 1N4148/1N4007 diodes, ceramic and electrolytic capacitors, 6 × 6 mm buttons, slide
  switches, potentiometers, 9 V block, AA holder, lab supply with current limit, multimeter
  (V/A/Ω), Arduino Nano and Raspberry Pi Pico with pin programs. Jumper wires in eight colours
  arc from hole to hole; test probes measure between any two holes. The circuit runs live
  (`pcb::breadboard`): modified nodal analysis with Newton–Raphson, Shockley diodes with series
  resistance (LED forward voltage at 20 mA per colour), backward-Euler capacitors, CV/CC lab
  supply, a meter that loads the circuit like a real one. LEDs glow with their current; buttons
  are held with the mouse; warnings for short circuits, LEDs without a series resistor, reverse
  voltage, overloaded resistors and GPIOs, reversed electrolytics, 5 V on 3.3 V pins and parts
  whose legs sit in one strip. Saved with the PCB project (`#[serde(default)]`, older files
  load), own `.breadboard.json` files, undo/redo, MCP tools `breadboard_new`,
  `breadboard_add_part`, `breadboard_add_wire`, `breadboard_edit_part`, `breadboard_remove`,
  `breadboard_undo`, `breadboard_info`, `breadboard_simulate`, `breadboard_save`,
  `breadboard_open` (`tests/breadboard.rs`, `tests/breadboard_mcp.rs`).
* **Breadboard: semiconductors, ICs and instruments** (palette *Weitere Bauteile*, 22 parts,
  drawn to their package dimensions – TO-92, TO-220 with optional heat sink, DIP-8/14 with
  pin-1 notch): BC547/BC557/2N2222 (Ebers–Moll), 2N7000/IRLZ44N (square law), Zener diodes
  2.7–12 V, L7805 and AMS1117-3.3 (dropout, thermal shutdown with a 6 s / 20 s heat-up),
  LM358, 74HC00/02/04/08/32/86, NE555, seven-segment display, RGB LED, 5 V relay (pull-in and
  release times, coil kick), DC motor (spins up with its mechanical time constant), active and
  passive buzzer, photoresistor GL5528, 10 kΩ NTC, inductor, polyfuse, function generator
  (sine/square/triangle/saw) and a two-channel oscilloscope with its own screen window
  (Vpp, mean, RMS, frequency, duty cycle). The solver takes nonlinear multi-terminal devices
  with limited Newton steps, source stepping when a circuit does not converge directly, and
  islands without any source are skipped. Time steps follow the fastest part; a speed control
  runs the simulation slower or faster than real time. Parts that are overloaded stay broken
  (burnt LED and resistor, shorted transistor, punched-through MOSFET) until replaced, also
  after saving. Twelve ready-made circuits (*Beispielschaltungen*: NE555 blinker, transistor
  switch, dark switch, MOSFET motor, 7805, LM358 amplifier, NAND gate, relay, RC filter,
  seven-segment, Zener). MCP: all new kinds in `breadboard_add_part`/`breadboard_edit_part`,
  `breadboard_scope`, `breadboard_repair`, `breadboard_new` with `example`, and
  `persist_damage` in `breadboard_simulate` (`tests/breadboard_ext.rs`,
  `tests/breadboard_examples.rs`).
* Creo Parametric 12 comparison: `docs/CREO_FEATURE_MATRIX.md`, `docs/CREO_GAPS.md`,
  `docs/CREO_IMPLEMENTATION_PLAN.md` (generated from `docs/creo_matrix_source.py`).
* Datum planes: Mittelebene / Winkelhalbierende, durch drei Punkte, normal zur Achse (durch
  Punkt), parallel durch Punkt – dialog, regeneration, MCP `add_datum_plane kind=…`
  (`tests/datum_planes.rs`).
* Datum plane tangent to a cylinder (parallel to a reference plane); datum axes through two
  points, along a straight edge / the axis of a circular edge, and the axis of a cylinder or cone;
  datum points offset from a coordinate system (cartesian, cylindrical, spherical), on an edge by
  ratio or length from either end (exact on straight and circular edges), and where an axis
  meets a plane (`tests/datum_axes_points.rs`).
* Shell: faces with their own thickness (planar or curved) and thickness outward; MCP
  `other_thickness`, `outward` (`tests/shell_options.rs`).
* Extrude side 2 up to the next surface or up to a plane / datum point; side 1 up to a datum
  point; revolve with a second-side angle; MCP `to_selected`, `side2`, `angle2`
  (`tests/depth_options.rs`).
* Relations: comparisons, `&` `|` `!`, nested IF … ELSE … ENDIF, sinh/cosh/tanh, mod,
  floor/ceil/round with decimals (`tests/relations_logic.rs`).
* Patterns: leave out single instances (dialog list, MCP `exclude`) (`tests/pattern_exclude.rs`).
* Parameter types Real / Integer / String / Yes-No, text expressions and functions (itos, rtos,
  search, extract, string_length, upper, lower), parameters in any order with cycle detection;
  MCP `set_parameters types` (`tests/parameter_types.rs`).
* Dimension patterns: each instance regenerated with incremented dimensions; MCP
  `add_pattern kind=dimension` (`tests/dimension_pattern.rs`).
* Extrude depth "Durch bis" up to a planar or cylindrical face; MCP `through_until`.
* Fill patterns with circular and spiral grids; MCP `add_pattern kind=fill`
  (`tests/fill_grids.rs`).
* Helical sweep with variable pitch (pitch points, exact turn angle).
* Shell: excluded faces – their features stay solid; MCP `exclude`.
* Revolve (Drehen) without friction: pick the axis outside the sketch (datum, hole/revolve or
  world axis), a "Dünn" option that thickens open or closed curves and stops at the axis, open
  half sections with both ends on the axis are closed along it, clearer messages; the sketcher
  no longer marks such half sections as open; a straight or circular edge as the axis,
  "Bis ausgewählt" (up to a plane through the axis or a datum point, both sides), one-sided
  "Dünn" and polylines thickened as one mitred wall; MCP `add_revolve
  axis/axis_edge/to/to2/thin/thickness/thin_side`; `tests/revolve_smooth.rs`.
* Round option "Feine Rundungen": finer round faces and mitred corners where two rounded edges
  meet (no more wedges/notches in the corners), also with "Flächen verlängern"; the mitred
  tools are applied one at a time locally (a whole-set union took over 15 minutes on large
  imported parts); `tests/fine_rounds.rs`.
* Fix: cutting a part with open slivers (e.g. built on an imported STL) left a rod of the cut
  tool standing outside the part. Local booleans now check the tool's surface pieces against
  the part's generalized winding number (`csg::tool_pieces`; `tests/cut_open_mesh.rs`).
* Generator keys for round, chamfer and shell faces; shell walls belong to the shell
  (`tests/generator_keys_round_shell.rs`).
* Replace references (Referenzen ersetzen) tool: tree context menu, MCP `replace_references`
  (`tests/replace_references.rs`).
* Parameter units (mmNs model units, unit check in relations) and &NAME in drawing notes
  (`tests/parameter_units.rs`).
* Sweep: direction from a plane, X-trajectory for the section's orientation.
* Sweep section plane control: normal to trajectory, normal to projection, constant normal
  direction (`tests/sweep_orientation.rs`).
* Volume helical sweep: a convex tool of revolution (section turned about its own centerline)
  moved along the helix (`tests/volume_helix.rs`).
* Variable section sweep: section dimensions may use TRAJPAR and TRAJn_X/TRAJn_Y of extra
  trajectories (`tests/variable_sweep.rs`).
* Point patterns (sketched points, datum points) and reference patterns that follow an existing
  pattern – e.g. a chamfer or a cosmetic thread on every patterned hole; MCP
  `add_pattern kind=point|reference` (`tests/point_reference_patterns.rs`).
* Advanced slicing features A01–I06 (see SLICER_ADVANCED_LEDGER.md): gap fill, scarf seams,
  textures, brick layers, arc overhangs, sub-layers, hole compensation, advanced infill and
  modifiers, adaptive support, G2/G3 arc fitting, G-code compression, tool changes, adaptive
  pressure advance, safe travel, dynamic cooling/acceleration, sequential printing,
  experimental non-planar layers and warp – all behind machine capability gates.
* Mesh analysis and repair (`slicer::meshfix`), CLI `mesh-check`.
* Signed distance field, ball-erosion hollowing, insert-pocket detection (`slicer::voxel`).
* Thermal model with accuracy levels, bridge sag, shrink (`slicer::physics`).
* Multi-objective optimiser with Pareto front over real slices (`slicer::optimize`).
* Filament database with per-value provenance, measured import, spools (`slicer::matdb`).
* Technology backends and output gating (`slicer::backend`).
* Experimental MSLA backend: masks, island/cup/trapped-resin checks, SL1 and PNG stack
  (`slicer::resin`), CLI `resin`.
* Tracking documents: IMPLEMENTATION_STATUS, ARCHITECTURE, ALGORITHMS,
  PERFORMANCE_BENCHMARKS, HARDWARE_COMPATIBILITY, EXPERIMENTAL_FEATURES, TESTING,
  KNOWN_LIMITATIONS.

### Changed
* Print panel has a ninth tab "Erweitert"; events moved to tab 9.

### Unchanged
* Planar slicing output, project and settings formats (new fields default to off).
