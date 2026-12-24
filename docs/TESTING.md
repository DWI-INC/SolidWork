# Testing

Run everything with `cargo test`. Status on 2026-12-20: **1021 passed, 0 failed, 1 ignored** (106 test binaries, run under a 4 GB memory guard)
(the ignored test predates this work). Creo comparison work added `tests/reference_owners.rs`,
`tests/datum_planes.rs`, `tests/datum_axes_points.rs`, `tests/shell_options.rs`,
`tests/depth_options.rs`, `tests/relations_logic.rs`, `tests/pattern_exclude.rs`,
`tests/topological_naming.rs`, `tests/parameter_types.rs`, `tests/dimension_pattern.rs` and
`tests/fill_grids.rs`, `tests/shell_walls.rs`, `tests/point_reference_patterns.rs`, `tests/variable_sweep.rs`, `tests/volume_helix.rs`, `tests/sweep_orientation.rs`, `tests/parameter_units.rs`, `tests/replace_references.rs`, `tests/generator_keys_round_shell.rs`, `tests/cut_open_mesh.rs`, `tests/fine_rounds.rs`, `tests/revolve_smooth.rs`; see `docs/CREO_IMPLEMENTATION_PLAN.md`.

Test runs that might misbehave (geometry robustness work) should run under a memory and time
limit: a shell regression (G-007) once filled all system memory. macOS ignores `ulimit -v`, so
use a watcher that polls the test process's RSS and kills it above a limit.

## Breadboard simulator (`tests/breadboard*.rs`)

Reference values are worked out independently in the tests. Linear circuits are compared at
1e-9 relative (the solver is exact apart from floating point). Diode circuits are compared at
1e-7 relative against a bisection of the same Shockley equation (Newton stops below 1e-10 V on
the junction). The capacitor test matches the backward-Euler recursion at 1e-9, and the
analytic charge curve at 1e-3 (the method's own error at dt/τ = 1e-3).

| Area | What is checked |
|---|---|
| Geometry | 830/400 contacts, 2.54 mm pitch, 7.62 mm channel, rails in groups of five, symmetric board, every hole name parses back |
| Strips | a–e and f–j per column, whole-length rails, split rails, jumpers, the GND pins of a Nano joined, occupied/missing holes refused |
| Linear | divider on a 9 V block (1.5 Ω internal), potentiometer wiper, multimeter loading 10 MΩ / shunt 0.05 Ω / Ω range, OL |
| Diodes | red LED + 470 Ω (Shockley, KCL, KVL), forward voltage at 20 mA for every colour, reversed LED dark + reverse-voltage warning, LED without resistor burns, 1N4148 |
| Limits | battery short on one strip and across the rails (6 A), lab supply CC at its limit and CV below it, resistor over its rating, legs in one strip |
| Switches | example circuit button, button turned so it is always closed, slide switch sides |
| Time | RC charging step by step, reversed electrolytic |
| Boards | Nano GPIO + LED (25 Ω driver), GPIO overload, Nano fed through 5V (3V3 from its regulator), Pico button with pull-up and `Follow`, 5 V on a 3.3 V GPIO |
| Files / 3D | JSON round trip, old breadboard and old PCB project files, value parsing, scene with glowing LED, colour code |
| MCP | tools listed, LED circuit equals the library result, edit and undo, strips report, errors, example with a pressed button, save/open, Nano and RC |

### Extended parts (`tests/breadboard_ext.rs`, `tests/breadboard_examples.rs`, unit tests in `pcb::bb_models`, `pcb::bb_parts`, `pcb::bb_sim`)

Semiconductor references are solved in the test files from the published model equations
(Ebers–Moll, square law, Shockley with breakdown offset) by their own Newton or bisection,
including the supply's 5 mΩ: 1e-7 relative. Device Jacobians are checked against central
differences (1e-4; the regulator's output is smoothed over 0.2 µV, so its step is 1 nV).
Time-domain checks state their backward-Euler and sampling error next to each tolerance
(0.2–1 %); NE555 periods use the exact threshold crossings including the discharge
transistor and the scope's 1 MΩ.

| Area | What is checked |
|---|---|
| Transistors | NPN switch and PNP high side against Ebers–Moll, saturation status; MOSFET switch against the square law and R_DS(on) 22 mΩ; open gate warning |
| Zener / regulator | Zener voltage against its breakdown equation; 7805 regulates (20 mΩ), dropout 2 V, thermal shutdown at 3.5 W, heat sink 77 °C, heat-up in time steps (τ = 6 s) |
| Op-amp / logic | non-inverting gain 11 within 2e-4 (open-loop gain 1e5), comparator, common-mode warning, no supply; 74HC00 truth table with LED, open inputs, outputs one step late; DIP footprints straddle the channel |
| Timers / relays | NE555 astable frequency, duty and levels, RESET open; relay pull-in and release, coil kick with and without flyback diode |
| Others | motor DC current and spin-up to ω = k·i/b, LDR/NTC dividers, polyfuse trip, seven-segment "1", RGB LED channels, function generator into an RC low-pass with scope, passive and active buzzer |
| Damage / files | burnt parts stay broken, save/load broken, repair, shorted transistor; JSON round trip and old files; every catalogue part simulates and draws |
| Examples | all twelve examples build, converge without damage, round-trip and draw; each works as described (button, blink frequency, dark switch, motor current, 5 V, gain 11, NAND, relay, RC curve, display, Zener) |
| MCP | new kinds and tools listed, example + scope measurements, generator edit, transistor circuit, damage persisted and repaired, unknown models refused |

## Platform modules (unit tests in each file)

| Module | Tests | What is checked |
|---|---|---|
| `slicer::meshfix` | 6 | closed cube printable; STL soup with holes + flipped face repaired to 1000 mm³; inverted + duplicate + degenerate fixed; holes touching at a vertex are two loops (deterministic); self-intersection and 0.3 mm plate thickness; concave ear clipping area |
| `slicer::voxel` | 3 | SDF vs analytic box distance (< 0.36 mm at 0.5 mm cells), max depth, cell budget error; hollowing closes top/bottom and leaves 16 × 16 mm cavity; magnet pocket found under the right layer |
| `slicer::physics` | 4 | Fast = closed-form exponential; Standard steady state = network solution (0.01 °C) and continuum (0.4 °C); slower layers cool more; sag ∝ L⁴, 1/h²; shrink strain; High level refused |
| `slicer::optimize` | 2 | dominance and ranks; real slices give a front with ≥ 2 members, none dominated, constraint filters, deterministic sampling |
| `slicer::matdb` | 2 | measured overrides estimate, CSV errors, newer DB version refused, round trip; recommendations (heat, flexible, outdoor), spool consumption |
| `slicer::backend` | 1 | outputs bound to technologies, unavailable technologies refused |
| `slicer::resin` | 3 | mask area vs polygon (±0.05 mm²), binary without AA, holes dark; suction cup, trapped resin, island, volume, out-of-area error; SL1 round trip (CRC, names, PNG size, lit pixels), CRC-32 check value |

## Machine cameras (`tests/machine_cameras.rs`, unit tests in `machcam`, `app::machinecam`, `app::camwizard`)

Servers on this computer: ffmpeg (MJPEG) and Python (pictures) as foreign ones; stand-ins for RTSP(S), Moonraker,
OctoPrint, Artillery and Bambu Lab, with RTP recordings and video made by ffmpeg in `tests/data/camera`
(`tls-key.der` there is a key made for the tests only). Checked are colours and orientation of the pictures, sign-in, certificates, consent before any
connection, secrets in messages and settings, reconnecting, the limits and leaving at once.

## Manual / end-to-end checks done

* `solidwork-cli mesh-check` on a generated gear (exit 0) and a broken STL (repaired to a
  closed 1000 mm³ cube).
* `solidwork-cli resin` on the gear; `unzip -t` reports no errors in the `.sl1`.

## Not covered

Physical prints, printer firmware acceptance of SL1 archives, UI panels for the new modules
(none exist yet).
