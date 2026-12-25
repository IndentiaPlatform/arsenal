//! Compat-side content inventories: what the native scanners do not
//! catalogue in a generic repository (plan phase 8). Each submodule is a pure
//! function of the file's name and bytes; [`crate::compat::scan::findings`]
//! stores what they find as components of the artifact.

pub mod archive;
pub mod image;
pub mod model;
pub mod sbom;
