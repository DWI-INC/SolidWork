//! Exact boundary representation (B-rep): solids bounded by faces that lie on true surfaces
//! (planes, cylinders, cones, spheres, tori, surfaces of revolution and extrusion), trimmed by
//! edges on true curves (lines, circles, polylines), with full topology (body → face → loop →
//! coedge → edge → vertex) and pcurves of every edge in its faces' parameters.
//!
//! The polygon kernel (`csg`, `topology`) still combines solids; bodies built here are
//! tessellated into it watertight and with the same face tags, and the builders fall back to
//! the polygon generators whenever a profile has no exact form yet.

pub mod blend;
pub mod blendnet;
pub mod boolean;
pub mod geom;
pub mod heal;
pub mod lumps;
pub mod make;
pub mod offset;
pub mod primitives;
pub mod profile;
pub mod query;
pub mod tess;
pub mod topo;

pub use geom::{Curve, Surface, TessOptions};
pub use topo::{Body, Edge, Face};
