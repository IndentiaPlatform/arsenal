//! Federated repositories (plan F0.3).
//!
//! A federated repository is a fork **local** repository whose compat row
//! says `rclass = 'federated'` (migration 700). `RClass::Federated` carries
//! that through the repository API: it is created as a local
//! (`RClass::repo_type`), gets the local defaults and is echoed as
//! `federated` / `FEDERATED`. There is no federation runtime
//! ([LATER], REQ-AF-REPOS-013).
