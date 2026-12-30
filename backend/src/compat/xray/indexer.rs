//! The indexer `jf scan` and `jf docker scan` download (plan task 10.2;
//! REQ-XRAY-DATA-110/111/113).
//!
//! `GET /xray/api/v1/indexer-resources/download/<os>/<arch>` answers the
//! executable the CLI saves verbatim as `indexer-app` and runs locally. The
//! vendor indexer cannot be shipped, so every unix `<os>/<arch>` gets the
//! same clean-room POSIX shell script, `data/arsenal-indexer.sh`. It speaks
//! the vendor's command line, as recorded in plan task 10.1:
//! - `indexer-app version` prints `jfrog xray indexer-app version <v>`; the
//!   CLI names its cache directory after the last word, which must be the
//!   `xray_version` of `system/version` ([`XRAY_VERSION`] is filled in here).
//! - `indexer-app graph <file> --temp-dir <dir>` prints one graph node on
//!   stdout (exit `0`) or exits `3` for a file it does not support. It reads
//!   npm tarballs, wheels, Maven jars and `docker-archive` / `oci-archive`
//!   image tarballs (Alpine and Debian/Ubuntu OS packages from the layers;
//!   the root's `properties.package_type` tells `docker` from `oci`).
//!
//! The script needs `sh`, `tar`, `awk`, `sed` and a SHA tool on the client,
//! so Windows gets `404`: there is no indexer for it.

use axum::extract::Path;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::xray::system::XRAY_VERSION;

/// The script as embedded, with a version placeholder.
const SCRIPT: &str = include_str!("data/arsenal-indexer.sh");
/// The placeholder [`script`] replaces with [`XRAY_VERSION`].
const VERSION_PLACEHOLDER: &str = "@XRAY_VERSION@";

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new().route(
        "/xray/api/v1/indexer-resources/download/{os}/{arch}",
        get(download),
    )
}

/// The indexer script, reporting [`XRAY_VERSION`].
pub fn script() -> String {
    SCRIPT.replace(VERSION_PLACEHOLDER, XRAY_VERSION)
}

/// Whether an indexer is served for `os` (a Go `GOOS`).
pub fn supported_os(os: &str) -> bool {
    !os.eq_ignore_ascii_case("windows")
}

/// The `404` for an operating system without an indexer.
pub fn unsupported(os: &str, arch: &str) -> XrayError {
    XrayError::new(
        StatusCode::NOT_FOUND,
        format!("indexer is not available for {os}/{arch}"),
    )
}

async fn download(_user: CompatUser, Path((os, arch)): Path<(String, String)>) -> Response {
    if !supported_os(&os) {
        return unsupported(&os, &arch).into_response();
    }
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"indexer-app\"",
            ),
        ],
        script(),
    )
        .into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_reports_the_service_version() {
        let s = script();
        assert!(s.starts_with("#!/bin/sh\n"));
        assert!(!s.contains(VERSION_PLACEHOLDER));
        assert!(s.contains(&format!("VERSION='{XRAY_VERSION}'")));
    }

    #[test]
    fn the_script_keeps_the_cli_contract() {
        let s = script();
        // the CLI parses the last word of `version` and treats exit 3 as "skip"
        assert!(s.contains("jfrog xray indexer-app version %s"));
        assert!(s.contains("UNSUPPORTED=3"));
        assert!(s.contains("--temp-dir"));
        for kind in ["docker", "oci"] {
            assert!(s.contains(&format!("kind={kind}")));
        }
    }

    #[test]
    fn only_windows_has_no_indexer() {
        for os in ["linux", "darwin", "freebsd"] {
            assert!(supported_os(os), "{os}");
        }
        assert!(!supported_os("windows"));
        assert!(!supported_os("Windows"));
        let e = unsupported("windows", "amd64").into_response();
        assert_eq!(e.status(), StatusCode::NOT_FOUND);
    }

    /// Runs the embedded script with `sh` (when there is one) on generated
    /// fixtures: version, unsupported files, an npm tarball, an image tar.
    #[cfg(unix)]
    mod run {
        use super::*;
        use std::process::Command;

        fn sh_available() -> bool {
            Command::new("sh")
                .arg("-c")
                .arg("command -v tar awk sed")
                .output()
                .is_ok_and(|o| o.status.success())
        }

        fn indexer(dir: &std::path::Path) -> std::path::PathBuf {
            let p = dir.join("indexer-app");
            std::fs::write(&p, script()).unwrap();
            p
        }

        fn graph(dir: &std::path::Path, file: &str) -> (i32, String) {
            let out = Command::new("sh")
                .arg(indexer(dir))
                .args(["graph", file, "--temp-dir"])
                .arg(dir.join("tmp"))
                .current_dir(dir)
                .output()
                .unwrap();
            (
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stdout).into_owned(),
            )
        }

        fn sh(dir: &std::path::Path, cmd: &str) {
            let ok = Command::new("sh")
                .arg("-c")
                .arg(cmd)
                .current_dir(dir)
                .status()
                .unwrap()
                .success();
            assert!(ok, "{cmd}");
        }

        #[test]
        fn version_ends_with_the_service_version() {
            if !sh_available() {
                return;
            }
            let dir = tempfile::tempdir().unwrap();
            let out = Command::new("sh")
                .arg(indexer(dir.path()))
                .arg("version")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert_eq!(text.split_whitespace().last(), Some(XRAY_VERSION));
        }

        #[test]
        fn unsupported_files_exit_3() {
            if !sh_available() {
                return;
            }
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("decoy.txt"), "not a package\n").unwrap();
            std::fs::write(dir.path().join("broken.tgz"), "not gzip").unwrap();
            assert_eq!(graph(dir.path(), "decoy.txt").0, 3);
            assert_eq!(graph(dir.path(), "broken.tgz").0, 3);
        }

        #[test]
        fn an_npm_tarball_becomes_its_component() {
            if !sh_available() {
                return;
            }
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("src/package")).unwrap();
            std::fs::write(
                dir.path().join("src/package/package.json"),
                r#"{ "name": "@scope/left-pad", "repository": {"type":"git","url":"x"},
  "version": "1.3.0", "license": "WTFPL", "dependencies": {"name": "nope"} }"#,
            )
            .unwrap();
            sh(dir.path(), "tar -czf left-pad-1.3.0.tgz -C src package");
            let (rc, out) = graph(dir.path(), "left-pad-1.3.0.tgz");
            assert_eq!(rc, 0, "{out}");
            let v: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(v["component_id"], "npm://@scope/left-pad:1.3.0");
            assert_eq!(v["licenses"], serde_json::json!(["WTFPL"]));
            assert_eq!(v["sha256"].as_str().unwrap().len(), 64);
            assert_eq!(v["path"], "left-pad-1.3.0.tgz");
        }

        #[test]
        fn a_docker_archive_lists_its_alpine_packages() {
            if !sh_available() {
                return;
            }
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path();
            std::fs::create_dir_all(p.join("layer/etc")).unwrap();
            std::fs::create_dir_all(p.join("layer/lib/apk/db")).unwrap();
            std::fs::write(
                p.join("layer/etc/os-release"),
                "ID=alpine\nVERSION_ID=3.10.9\n",
            )
            .unwrap();
            std::fs::write(
                p.join("layer/lib/apk/db/installed"),
                "P:musl\nV:1.1.22-r4\nL:MIT\n\nP:busybox\nV:1.30.1-r5\nL:GPL-2.0\n",
            )
            .unwrap();
            std::fs::create_dir_all(p.join("img")).unwrap();
            sh(p, "tar -cf img/abc.tar -C layer etc lib");
            std::fs::write(
                p.join("img/manifest.json"),
                r#"[{"Config":"cfg123.json","RepoTags":["alpine:3.10"],"Layers":["abc.tar"]}]"#,
            )
            .unwrap();
            sh(p, "tar -cf image.tar -C img manifest.json abc.tar");
            let (rc, out) = graph(p, "image.tar");
            assert_eq!(rc, 0, "{out}");
            let v: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(v["component_id"], "docker://alpine:3.10");
            assert_eq!(v["sha256"], "cfg123");
            assert_eq!(v["properties"]["package_type"], "docker");
            let ids: Vec<&str> = v["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n["component_id"].as_str().unwrap())
                .collect();
            assert_eq!(
                ids,
                [
                    "alpine://3.10:musl:1.1.22-r4",
                    "alpine://3.10:busybox:1.30.1-r5"
                ]
            );
        }
    }
}
