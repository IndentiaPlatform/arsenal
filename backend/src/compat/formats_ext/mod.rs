//! Format extras under `/artifactory/api/<fmt>/...` that the native format
//! handlers do not answer in the Artifactory shape (compat/PLAN-core.md
//! phase 6). Each module is reached from one branch of
//! [`super::content`]'s dispatch.

pub mod docker_v1;
pub mod nimmodel;
pub mod npm;
pub mod nuget_push;
pub mod pods;
pub mod pub_semver;
pub mod pypi_xmlrpc;
pub mod terraform;
