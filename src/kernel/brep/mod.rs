//! Exact boundary representation (B-rep): solids bounded by faces that lie on true surfaces
//! (planes, cylinders, cones, spheres, tori, surfaces of revolution and extrusion), trimmed by
//! edges on true curves (lines, circles, polylines), with full topology (body → face → loop →
//! coedge → edge → vertex) and pcurves of every edge in its faces' parameters.
//!
//! The polygon kernel (`csg`, `topology`) still combines solids; bodies built here are
//! tessellated into it watertight and with the same face tags, and the builders fall back to
//! the polygon generators whenever a profile has no exact form yet.

pub mod geom;
pub mod make;
pub mod profile;
pub mod tess;
pub mod topo;

pub use geom::{Curve, Surface, TessOptions};
pub use topo::{Body, Edge, Face};
