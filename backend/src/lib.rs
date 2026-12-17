//! Artifact Keeper - Backend Library
//!
//! Open-source artifact registry supporting 13+ package formats.

// A CI test-shard build (`--features test-shard-<name>`, see
// scripts/ci/test-shards.py) compiles only that shard's inline test modules,
// so `#[cfg(test)]` helpers and imports shared between shards are
// legitimately unused in some of them, and a helper module such as
// `scanner_service::test_helpers` can end up looking like a misplaced last
// test module to `clippy::items_after_test_module`. Relax exactly those
// lints, and only in that build: the ordinary build compiles every test
// module and keeps all three (Check Rust's clippy runs it with `-D warnings`).
#![cfg_attr(
    all(test, ak_test_shard_subset),
    allow(dead_code, unused_imports, clippy::items_after_test_module)
)]

#[macro_use]
mod macros;

/// CI test-surface contract (#3494): every backend/tests/ target must be
/// wired into a workflow or carry a justified exemption. Lives in the lib so
/// `--lib` (which every CI Rust-test job runs) always executes the gate.
mod ci_test_surface;

pub mod api;
pub mod build_info;
pub mod cli;
pub mod compat;
pub mod config;
pub mod db;
pub mod error;
pub mod formats;
pub mod grpc;
pub mod models;
pub mod services;
pub mod storage;
pub mod telemetry;
// Test-harness plumbing (DB skip-vs-fail decision, #2924). Always compiled so
// both the crate's `#[cfg(test)]` unit tests and the out-of-crate integration
// tests under `backend/tests/` (which see the library without `cfg(test)`) can
// share one place; `#[doc(hidden)]` because it carries no production behavior.
#[doc(hidden)]
pub mod testing;
pub mod util;

pub use config::Config;
pub use error::{AppError, Result};
