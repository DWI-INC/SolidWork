# Kernel roadmap: from polygon CSG to an exact B-rep kernel

The kernel (`src/kernel`; measured size and the long-term plan: [KERNEL_STATUS.md](KERNEL_STATUS.md)) combines solids as polygon meshes (`csg.rs`, BSP
trees) and puts exact geometry back afterwards (`model::exact_snap`). Its exact B-rep
(`kernel::brep`) builds bodies but cannot combine them. The goal is a kernel that intersects,
splits and joins exact faces itself. Each stage below is a working piece the application uses
when it lands, with tests and before/after timings. None of it is a rewrite for its own sake.

| Stage | What | Size (est.) | Used by | State |
|---|---|---|---|---|
| 1 | Surface–surface intersection (`kernel::ssi`) | 1.7k | exact STEP edges | **done** |
| 2 | Face–face intersection of trimmed faces (`ssi::trim`, `model::exact_faces`) | 0.7k | assembly interference curves | **done** |
| 2b | Pcurves, curve splitting at crossings, curve graphs and loops, exact region moments (`ssi::pcurve`, `ssi::graph`) | 0.8k | exact Querschnitt analysis | **done** |
| 3 | B-rep boolean: intersection graph, face splitting, in/out classification, sewing | 8–12k | extrude/revolve/hole/pattern features (polygon CSG stays as fallback) | **3a, 3b done** |
| 4 | Healing and tolerances: merge near-coincident faces, drop tiny edges and slivers, check closed shells | 3–5k | every boolean result, STEP import | **4a done** (sewing, `brep::heal`) |
| 5 | Exact rounds and chamfers on the B-rep (rolling ball on analytic face pairs, blend surfaces) | 8–10k | round/chamfer features | |
| 6 | Offsets, shells, draft on the B-rep (`brep::offset`) | 4–6k | shell, thicken, draft | **6a done** (shell, draft) |
| 7 | Free-form: robust NURBS–NURBS marching, trimmed-surface tessellation, knot tools | 5–7k | surface features, imported free-form parts | |
| 8 | STEP import straight into B-rep bodies | 2–3k | import, then booleans on imported parts | **8a, 8b done** (one or several solids) |

## Stage 1 (done): `src/kernel/ssi`

- `field.rs`: every surface as a signed distance field with gradient and Hessian (closed forms
  for plane, cylinder, cone, sphere, torus; projection plus finite differences otherwise).
- `analytic.rs`: closed forms: plane with plane/sphere/cylinder/cone (lines, circles, conics,
  reusing `intersect::plane_*`), plane with torus (across or through the axis), any two
  surfaces of revolution on one axis (meridian intersection: circles), parallel cylinders
  (lines), two spheres.
- `march.rs`: predictor–corrector tracing with curvature-controlled steps (curvature of the
  intersection curve from both Hessians), target, closure, bounds and singular-point stops,
  and tracing through a chain of anchor points.
- `fit.rs`: cubic B-spline interpolation on arc-length parameters with error-driven point
  selection. Centripetal parameters on an uneven subset make the spline wobble (1.5e-4 off a
  circle where arc length gives 1e-6).
- `edge.rs`: the exact curve of a mesh edge chain between two exact faces: line, circle,
  ellipse, or a traced and fitted spline within tolerance.
- `mod.rs`: `intersect`: all branches in a box, from grid seeds traced both ways.

Used by `model::step_export`: edges between two exact faces are written on the true
intersection curve (`SW_STEP_NO_SSI=1` switches back for comparison). Cross-drilled boss:
edge curves were 7.8e-3 off the surfaces and are now 1.7e-5 off. Slanted cuts through
cylinders are now written as `ELLIPSE`, not as splines through mesh points.

## Stage 2 (done): face–face intersection

- `ssi/trim.rs`: `TrimmedFace` is an exact surface plus the triangles it covers and the
  surfaces of its neighbours across each boundary edge. The inside test is exact up to the
  boundary chords. `face_face` seeds from crossing triangles, traces both ways until the curve
  leaves either face, and puts the end on the corner of three surfaces (the curve meets the
  neighbouring face's surface there). Curves along a face boundary are contact, not crossing,
  and are dropped. Each curve gets its exact geometry and length (`EdgeGeom::length`).
- `model/exact_faces.rs`: `PlacedPart` holds a regenerated part moved into place, with each
  face's exact surface and box; trimmed faces are built only for the face pairs whose boxes
  meet and whose surfaces can cross, in parallel when there are many.
- `model::assembly::interference_curves`: used by "Globale Durchdringung". The result window
  lists the curves per pair (count and kind, total length), the message gives the total, and
  the viewport draws the curves in red (not in the exploded view).
- Release timing (`examples/interfbench.rs`), extra time on top of the volume check:

  | Assembly | Volume check | Curves |
  |---|---|---|
  | plate + pin | 0.4 ms | 0.6–0.9 ms |
  | crossing pins | 1.0 ms | 3.0 ms |
  | planetary gearbox | 58 ms | 13 ms |

- Limitation: faceted spline teeth (a gear profile written as a polyline) cross along facet
  edges when exactly half a tooth out of phase. Those crossings read as contact, so the
  planetary case reports the overlap volume but no curves.

## Stage 2b (done): pcurves, splitting, loops

- `ssi/pcurve.rs`: a curve on a face in its surface's (u, v), unwrapped across the seam, u at
  a pole taken from the neighbours; `crossings` finds where two pcurves on one surface cross,
  over every periodic shift.
- `ssi/graph.rs`: `split_at_crossings` cuts curves where they cross on a shared surface (the
  point refined onto all three surfaces) or where one ends on another; pieces keep their exact
  geometry over a sub-span. `build` joins ends into vertices, `loops` walks directed loops, and
  `curve_moments` integrates area, first and second moments and boundary length along the
  exact geometry (Green's theorem, Gauss–Legendre).
- `model::exact_faces::plane_section`: the plane cut of a part from the curves the plane cuts
  from each face (exact faces through `face_face`, others through their mesh polygons), each
  run with the material on its left. Refused (falls back to the mesh) when the plane misses
  the part, runs along a face, or the curves do not close.
- Used by Analyse → "Querschnitt-Masseneigenschaften": exact area, perimeter and centroid, plus
  the second moments about the centroid, principal moments, and the curve kinds of the boundary.
- Fix in `TrimmedFace`: at a boundary corner, every boundary edge there is checked (a corner
  closest point used to miss the edges of the neighbouring triangles, so curve ends at face
  corners stopped up to one chord error early and were not snapped).
- Release timing (`examples/sectbench.rs`), mesh section against the exact one:

  | Part (faces) | Mesh | Exact | Area error mesh → exact |
  |---|---|---|---|
  | rod Ø10, cut across (3) | 0.003 ms | 0.35 ms | 1.3e-1 → 4e-14 |
  | cross-drilled boss through the hole (6) | 0.006 ms | 1.2 ms | 3.7e-1 → 9e-14 |
  | bracket demo (21) | 0.013 ms | 2.5 ms | both 1880 exactly (planar cut) |
  | heavy demo part (69) | 0.04 ms | 8.1 ms | both 1880 exactly |

  Interference curves and STEP export timings are unchanged by the corner fix.
- Not yet: the curves are not fitted as 2D splines (the uv polyline plus the exact 3D geometry
  is enough for splitting); graph vertices where more than two edges meet are found but not
  yet walked into face loops (stage 3 needs that, with the face's orientation).

## Stage 3a (done): exact booleans in regeneration

- `kernel::brep::boolean` (about 1k lines): `boolean(a, b, Union | Subtract | Intersect)`.
  Each face gathers its own edges, the stage 2 intersection curves and the edges of coincident
  faces of the other body; `split_at_crossings` and `build_graph` cut them into pieces; the
  pieces are traced into regions in uv; one sample point per region classifies it (in, out, on
  a coincident face with the same or the opposite normal). Kept regions are sewn on exact
  vertices (each refined onto its three most independent surfaces) and exact curves (lines,
  arcs and ellipses rebuilt through those vertices, splines and saddle curves kept), then the
  body is validated. Anything it cannot do is an `Err`, never a wrong body.
- `brep::tess` tessellates trimmed curved faces (constrained Delaunay of the boundary and an
  interior uv grid) so split cylinder and cone faces mesh cleanly.
- `Body::append` puts the shells of another body beside the body's own (touching ones: stage 8b).
- Regeneration (`model::regen`): `TagAllocator` keeps the solid's exact body and each tool
  feature's exact body, keyed by a fingerprint of the polygons they belong to. `apply_tool`
  and patterns run the B-rep boolean when both are known and fall back to polygon CSG
  otherwise (or with `SW_NO_BREP_BOOL=1`). Pattern instances whose boxes are apart go into one
  boolean, so the solid is prepared once. `SW_BREP_CHECK=1` asserts every exact result's
  volume against the polygon kernel's (the whole suite passes with it).
  `RegenResult::exact_booleans` lists the features that went the exact way.
- Solved exactly (tests in `brep::boolean`, `tests/brep_boolean.rs`): overlapping blocks,
  through and blind holes, holes flush with faces, stacked and side-by-side blocks sharing a
  face, a slot flush with three faces, crossing rods (saddle edges), a pin filling its hole
  (coincident cylinders), a cross hole through two holes, merged pattern tools.
  Refused (polygon fallback): bodies touching only along an edge (non-manifold result).
- The bracket and the heavy demo part are built on exact bodies from the first feature to the
  last (all 5 solid features, the 60-hole pattern included); every face is exact and the
  volume matches the polygon kernel within 0.2 %.
- Release timings (`examples/boolbench.rs`, best of 5, whole regeneration):

  | part | polygon CSG | exact B-rep | polygons |
  |---|---|---|---|
  | bracket | 13.4 ms | 38.8 ms | 2108 → 1952 |
  | heavy demo part (60 holes) | 68.8 ms | 345 ms | 9016 → 8160 |

  Fixes on the way: a pattern first cost 4.6 s (each instance re-prepared the whole solid;
  merged now), the exact volume check after every boolean cost 60–150 ms (now only under
  `SW_BREP_CHECK`), and coincident edges were split before being dropped (2.3 s on one face
  of the pin case; dropped first now, measured on the exact curves).
- Left for 3b: mirrors, non-manifold touching, speed (below).

## Stage 3b (done): mirrors, touching bodies, speed

- `query::mirrored`: a body reflected exactly. Surfaces and curves keep their parameters;
  surfaces of revolution get a right-handed frame back (y turned over, u negated in the
  pcurves), each face's sense is set from its mapped normal, every loop is reversed.
- Mirror features run on the exact bodies: mirrored features (like a pattern with one mirror
  instance) and the whole solid mirrored and united with itself.
- Bodies meeting only along an edge: `split_shared_edges` sorts the four faces around such an
  edge, pairs each with its neighbour across the solid wedge and gives each pair its own edge:
  two closed shells that touch. A rod lying on a plate (tangent line contact) is solved too.
- Speed, per boolean:
  - the tolerance scale came from `query::bbox`, which samples every face at 1° (157 of
    182 ms for one hole in the 60-hole part); vertices and edge samples now;
  - face preparation, the containment tree and the face-pair intersections run on all cores
    (`kernel::par_map`, shared with `model::exact_faces`);
  - faces nothing crosses, outside the other body's box, skip classification.
- Release timings (`examples/boolbench.rs`, best of 5, whole regeneration):

  | part | polygon CSG | exact, 3a | exact, 3b |
  |---|---|---|---|
  | bracket | 13.5 ms | 38.8 ms | 16.6 ms |
  | heavy demo part (60 holes) | 70.7 ms | 345 ms | 115 ms |

- Tests: `brep::boolean` (mirrored bodies, edge contact in both orders, rod on a plate) and
  `tests/brep_boolean.rs` (the bracket with a mirrored hole, the bracket mirrored whole across
  a side face: every feature exact, every face exact, volume and face count equal to the
  polygon kernel's).
- Next (3c): rounds and chamfers after a boolean still drop to polygons (exact blends are
  stage 5); shells, drafts and sheet metal too. The remaining gap to polygon CSG is mostly the
  containment tree (a finer tessellation of the whole solid on each boolean) and tessellating
  the result: both could reuse the faces a boolean leaves unchanged.

## Stage 3c (done): exact rounds and chamfers, faster classification

- `brep::blend::edge_tool` builds the material a constant round or chamfer takes away (or,
  on a concave edge, adds): the section in the plane normal to the edge, flush with both faces,
  swept along a straight edge or revolved about a circular one. `Regen::exact_edge_tools`
  finds each edge's exact faces through their tags, recognises the path (`edge_path`: a line
  between two planes, or a circle between planes square to its axis and coaxial cylinders or
  cones) and subtracts or adds the tools with the exact boolean. Rounds with constant radius or chord
  and chamfers of every distance kind (DxD, D1xD2, AnglexD, OxO, O1xO2, offset or tangent
  distances) go exact when no corner needs a transition; anything else uses the polygon path
  as before.
- Boolean robustness found on the way (circular tools on a rod):
  - an edge shared by two coincident faces of the other body is taken once;
  - foreign coincident edges partly along own edges are cut at the own vertices, and the
    pieces along own edges dropped;
  - a seam whose neighbour across is the same surface is split against a plane through it;
  - curved polylines' boxes are padded by their chord sag, so no crossing is missed;
  - T-junctions are measured on the exact curves, not on chords;
  - a piece one face keeps whole is cut where pieces of the faces across it end.
- Speed, per boolean:
  - containment first tests the face meshes the boolean already built; only points within
    their sag of a face are decided on that face's exact surface, and only if that fails on a
    finer tessellation (built lazily);
  - faces are split and classified in parallel;
  - a region's sample point comes from scanlines (linear) instead of triangulating it: one
    region of the plate with 20 holes took 21 ms to triangulate.
- Release timings (`examples/boolbench.rs`, best of 5, whole regeneration):

  | part | polygon CSG | exact, 3a | exact, 3b | exact, 3c |
  |---|---|---|---|---|
  | bracket | 13.5 ms | 38.8 ms | 16.6 ms | 14.0 ms |
  | heavy demo part (60 holes) | 70.7 ms | 345 ms | 115 ms | 67.0 ms |

- Tests: `brep::blend` (prism, straight and revolved round volumes), `brep::boolean`
  (rounds and chamfers on a rod's rim and a block's edge, an inside point of a plate full of
  holes) and `tests/brep_boolean.rs` (the bracket with a round on the boss top and foot and a
  chamfer: every feature exact, the volume within 10⁻³ of the one worked out by hand;
  the polygon kernel loses the concave foot round there).
- Next (corner transitions: Stage 5a): variable and full rounds, shells, drafts and sheet metal on exact
  bodies; reusing the tessellation of faces a boolean leaves unchanged.

## Stage 6a (done): exact shells and drafts

- `brep::offset::with_surfaces` gives every face of a body a new surface and keeps the topology:
  vertices go to the point their faces' new surfaces share, edges to the curve their two surfaces
  share (a line or circle where it stays one, `ssi::edge_curve` otherwise), faces are rebuilt.
  Where faces are tangent or the same surface (seams, rounds), the missing condition is the
  *normal strip* of the edge: the plane, cylinder or cone its normals sweep.
- Refused with the place and reason (`MoveError`), never a wrong body: a face, edge or radius that
  would vanish, faces that part or no longer meet in a corner, faces that run into each other
  (triangle self-intersection test), surfaces without an exact offset.
- `offset_faces`, `tilt_faces` and `shell` build on it. Regeneration uses them for the Schale
  (inside, outside, own thickness per face) and the Formschräge; both fall back to the polygon
  path when there is no exact body, a case is refused, or a shell has excluded faces.
- Features after a shell or draft now keep working on the exact body.
- Tests: `brep::offset` (volumes of offset primitives, tangent faces, a cone, shells, a cross bore,
  refusals, a tilted bore rim that becomes an ellipse) and `tests/exact_shell_draft.rs` (through
  regeneration, the demo bracket against the polygon kernel).
- Release timings: not measured yet (`examples/boolbench.rs` has no shelled part so far).
- Left: faces that vanish or split, excluded faces, thickening quilts.

## Stages 4a and 8a (done): sewing, and STEP files as exact solids

- `brep::heal::sew` makes one closed body of loose trimmed faces: end points within the tolerance
  become one vertex, edges that run along each other one edge (cut first where the neighbour has a
  vertex on them), splinters go, vertices and curves move onto the exact surfaces of their faces,
  seams go, faces that reach more than half way round are halved (poles and cone tips included),
  and faces are turned until neighbours agree.
- What does not close is refused with the place (`HealError`): open edges, more than two faces at an
  edge, an edge off its faces, a boundary that does not close.
- `step_import::import_exact` reads faces with their own surfaces and curves (analytic, B-spline,
  swept and turned; voids too) and sews every solid with 0.00001, 0.001, then 0.01 mm. The import
  feature keeps the body (`ImportDef::body`, saved with the part), so booleans, rounds and shells
  after an import run on the true geometry. The mesh stays as fallback; the message says why.
- Accepted when the body is valid, its triangles enclose the volume of its surfaces within 2 %, and
  no face had to be turned; if one had to, the reader's own mesh must agree within 2 % as well.
- On the XIAO board (another system's file, 31 solids, each read alone) 30 become exact; the last
  one is refused for one spline face whose area integral and triangles disagree. The mesh reader
  takes two of its fillet rings the wrong way round their tube; the exact ones have the area worked
  out by hand.
- Projection onto spline surfaces keeps its start points (`NurbsSurface::start_points`) and follows
  a run from the point before (`Surface::project_near`): settling the edges of the slowest solid
  went from 26 s to 1.4 s (test build, loaded machine).
- Tests: `brep::heal` (bodies taken apart with noise, whole turns, poles, T-junctions, gaps),
  `step_import::exact` and `tests/step_heal.rs` (the bracket out and back in, with points rounded
  to 3 decimals; a cut on the import; saving; the board).
- Found by the cut on the import: a slot across a plane face with a round boundary (a boss, a bore)
  was refused by the exact boolean, imported or not, and went to the polygon kernel. The end of an
  intersection curve was only moved onto the boundary within the face's own chord error, which is
  zero for a plane, and points past the moved end stayed in the curve. `ssi::trim` now allows for
  the boundary's chord error (`rim_sag`) and takes those points out (`end_at_last`). Test:
  `slots_across_plane_faces_with_round_boundaries`, against volumes worked out by hand. Cuts that
  only touch a cylinder or graze it (0.1 mm on a radius of 18) may still be refused.
- Release timings: not measured yet.
- Left: a tolerance per vertex and edge in the body itself, closed spline
  surfaces with a seam, missing faces, slivers; the circuit-board parts still read the mesh only.

## Rules for every stage

- New code is reached from a feature, export or import path in the same change.
- New tests for each piece. `cargo test` stays green with no new warnings.
- Release timings on `examples/stepbench.rs` and `examples/loadbench.rs`, before and after.
- Fallback to the polygon path whenever the exact path refuses a case, never a failed regen.

## Stage 8b (done): several solids in one part, touching or not

- `brep::lumps` finds the solids of a body: the shells connected by edges, and each void with the
  smallest solid around it. `boolean` treats solids that lie close to one another one by one: a cut
  goes through every solid it meets and leaves the walls between them, a union joins exactly the
  solids the added one touches. So holes, patterns, mirrors, rounds and shells after an import work
  on assemblies in one file. Bodies whose solids are apart take the same way as before.
- The import sews each solid once and places the result (mirrored places too), so all solids of a
  file end up in one body. It is refused when the kernel does not find the same solids in it again.
  The message says how many there are, or which one kept the file from being exact.
- The last solid of the XIAO board failed for a spline face over 0.0007 of u that runs together in a
  point at an end of u. Spline surfaces of a file now go over [0, 1]² with such a pole at an end of v
  (`NurbsSurface::conditioned`), where the integrals and the tessellation expect it, and the
  projection reports it (`Proj::u_free`).
- Splines are evaluated without fetching memory (`spline::Table`); that took most of the import.
- Curve ends are looked for within the chord error of the face meshes, too far where a wall is only
  0.01 mm high (copper let into the board). A pair that is refused is done again with a sixteenth of
  that error on the faces where the bodies meet (`Side::refine_near`, 8 to 11 of 789 faces). An edge
  of one body that runs through a face of the other splits that face (`Ctx::edges_through`), so a
  hole centred on the side or corner of a plate is exact now.
- Measured on the XIAO board (release build, other builds running): import 4.9 s; a 0.4 mm drill
  through everything 0.2 to 6.6 s. A grid of 36 drills meets solids at 72 places: 65 exact, 7
  refused, none with a wrong volume. The second try saves about 40 of the 144 booleans.
- Tests: `brep::lumps` (stacks, nested balls, mirrors, touching tools, against volumes worked out by
  hand), `a_spline_with_its_pole_in_u_measures_and_meshes_right`, `a_drill_across_a_wall_of_a_hundredth`,
  `a_hole_centred_on_an_edge_or_a_corner`,
  `tests/step_heal.rs` (two plates that touch, drilled; the whole board: 32 solids).
- Left: STEP export writes solids that touch as facets (`step_export` works on the welded polygons),
  a scaled place in an assembly, a report per solid when only one of many fails, the 7
  refused drills above, which fall back to polygons (looked into so far: the button, where the drill
  nearly touches the edge of a fillet).

## Stage 5a (done): rounds that meet in a corner

- `brep::blendnet` makes one tool for all rounded edges that meet, instead of one tool per edge:
  the strips end in planes both sides share, so the new faces and the edges between them are laid
  down exactly and the boolean only cuts the part's own faces. Corners it makes, all with one radius:
  edges that run on into each other (line into arc: cylinder into torus), two edges of a corner of
  three planes (mitre, an ellipse), three edges of such a corner (a spherical triangle).
- The Round feature uses it wherever rounded edges share an end point (`meeting_rounds`,
  `exact_round_net` in `regen.rs`); tangent chains go to it edge by edge. Before, any corner, any
  tangent chain and Feine Rundungen took the whole feature to the polygon kernel, and with it
  everything after it.
- Safety: the tool has to be a valid closed body, and when it ends in corners all round, exactly its
  volume must come or go. Otherwise the feature falls back to the polygon rounds as before.
- Feine Rundungen are a matter of the mesh only now (`tessellate_fine`: 48 steps to a right angle on
  the faces of that feature); the mitre no longer depends on the option.
- Two faults that showed up on the way: `Topology` merged faces of different surfaces where the
  first facets along their edge are less than 4° apart (four mitred rounds were one face), and a
  cylinder strip with slanting ends was triangulated with inner points between the rulings, one row
  too many. Such strips are meshed along their rulings now (`tess::ruled`).
- Tests: `brep::blendnet` (blocks, a triangular prism, a pocket, a plate with rounded uprights,
  against formulas to 1e-9 and 1e-7), `tests/exact_rounds.rs` (the feature, with a hole and a shell
  after it).
- Measured (release build, best of 10, a block 60 × 40 × 30 with r = 5): the rim of one face 5.2 ms
  instead of 1.6 ms, all twelve edges 247 ms instead of 237 ms. The polygon result is still worked
  out every time as the fallback; for the twelve edges it takes nearly all of the time.
- Left, on the polygon path: different radii or convex and concave edges in one corner, more than
  three edges, corners with a curved face that is not tangent, setbacks, variable and full rounds,
  rounds that run over the border of a face, chamfer corners cut flat (Eckfase).
