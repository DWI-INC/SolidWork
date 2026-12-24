# Architecture – additive manufacturing

```
model / kernel (CAD, B-rep, BVH, exact predicates, CSG)
        │ tessellation / STL·3MF·OBJ import
        ▼
slicer::mesh ──► slicer::meshfix (analyse, repair)      slicer::voxel (SDF, hollowing, pockets)
        │
        ├─► backend::check(Technology, Output)  ── refuses output for the wrong technology
        │
        ├─ FDM (production) ───────────────────────────────────────────────┐
        │   slice ─► plan (walls, infill, support, events)                 │
        │            └─ advanced::pipeline (gated by advanced::machine)    │
        │   gcode::write ─► validate (round trip, collisions) ─► network   │
        │                                                                  │
        └─ MSLA (experimental) ─ resin::slice_job ─► masks ─► SL1 / PNG    │
                                                                           │
physics (thermal levels, bridge sag, shrink) ◄─ layer times ◄──────────────┤
optimize (Pareto over real slices) ─► plan + gcode stats ◄─────────────────┘
matdb (filament records with provenance, spools) ─► recommend, physics inputs
```

## Principles

* **Local first**: no module needs a network service; printer connections are optional.
* **Gates, not fallbacks**: an unavailable capability is refused with a reason
  (`advanced::machine::gate`, `backend::check`, `physics::Level::High`), never replaced by a
  silent cheaper result.
* **Provenance**: material values carry `Estimated` / `Manufacturer` / `Measured`; physics
  results carry their accuracy level and assumptions.
* **Existing formats unchanged**: new settings default to off; `Settings` JSON stays
  backwards compatible through `#[serde(default)]`.

## Modules added for the platform spec

| Module | Purpose |
|---|---|
| `slicer::meshfix` | mesh analysis, repair, wall thickness |
| `slicer::voxel` | signed distance field, ball-erosion hollowing, insert pockets |
| `slicer::physics` | thermal model (Fast/Standard), bridge sag, shrink |
| `slicer::optimize` | Latin-hypercube sampling + non-dominated sorting over real slices |
| `slicer::matdb` | filament database with provenance, measured import, spools, recommend |
| `slicer::backend` | technology list, status, allowed outputs |
| `slicer::resin` | MSLA masks, island / cup / trapped-resin checks, SL1 + PNG export |
| `machcam` | machine cameras: adapters per maker, streams, keychain (see MACHINE_CAMERAS.md) |
| `bin/solidwork-cli` | `mesh-check`, `resin` subcommands |
