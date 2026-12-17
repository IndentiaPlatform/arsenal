//! The Xray scanning engine (wave scan): index sets, scan state, findings,
//! policy evaluation and download blocking over the fork's native scanners.
//!
//! This module has no routes. It exposes `pub` functions to
//! [`crate::compat::xray`] (the HTTP surface) and to the one-line hooks in
//! the repository, content and npm handlers, plus a background worker that
//! [`crate::compat::xray::routes`] starts. The native scanner is used through
//! its public API and never edited.

pub mod blocking;
pub mod bom_import;
pub mod build;
pub mod cache;
pub mod custom;
pub mod cvss;
pub mod evaluate;
pub mod findings;
pub mod graph;
pub mod index;
pub mod inventory;
pub mod license_text;
pub mod oprisk;
pub mod report;
pub(crate) mod research;
pub mod sbom;
pub mod state;
pub mod view;
pub mod worker;
