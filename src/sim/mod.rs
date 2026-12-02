//! Live-Simulation solvers: voxel finite elements (statics, heat, modes) and lattice
//! Boltzmann flow, plus the glue that runs a study of the part on a worker thread.

mod element;
pub mod fea;
pub mod fluid;
pub mod mesh;
mod modal;
pub mod run;
mod system;
pub mod voxel8;
mod world;
