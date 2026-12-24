# Known limitations

* **Nothing is physically validated**: no printer or measuring equipment was used.
* **Self-intersections** are detected, not resolved; repair does not fix non-manifold edges
  (they are reported). Hole filling assumes the loop projects to a simple polygon; otherwise a
  centroid fan is used, which can be non-planar.
* **SDF** sign uses ray parity: needs a closed mesh; memory grows with (size/cell)³ – capped
  by `max_cells`.
* **Hollowing and pocket detection** are library functions; they are not yet settings of the
  FDM slicer or the resin job (no drain-hole placement).
* **Physics**: 1D conduction only; constant material properties; no crystallisation, no
  radiation, no adhesion → warping lift is not predicted. Levels High/Research are refused.
* **Optimiser**: strength and quality are indices; candidates are sampled, not evolved; cost
  needs a filament price in the profile.
* **Materials**: built-in filament values are generic estimates, not product data.
* **MSLA**: no support generation; no anti-aliasing calibration; SL1 orientation/mirroring as
  per format description, unverified; proprietary formats unsupported.
* **Credentials**: printer API keys are stored with the connection settings, not in an OS
  keychain (those of machine cameras are).
* **Machine cameras**: no physical camera or printer was tested; no WebRTC; H.264/H.265 and USB
  need an installed ffmpeg on Windows and Linux (see MACHINE_CAMERAS.md).
* **Not started**: NodeSlice, Farm scheduling, Vision, LiveSlice, plugin permissions, GPU,
  topology optimisation, direct B-rep slicing (see IMPLEMENTATION_STATUS.md).
