//! Nexus components over the native artifacts (N3.1): `GET
//! /v1/components?repository`, `GET|DELETE /v1/components/{id}`
//! (REQ-NEXUS-CONTENT-004, 005, 006).
//!
//! A component groups the live assets of one coordinate, per format:
//! - raw: every file is its own component, `name` its full path, `group`
//!   its directory, `version` `""`;
//! - maven2: the GAV read from the path (`<g/r/o/u/p>/<artifact>/<version>/<file>`);
//!   repository-level metadata (`maven-metadata.xml` beside the versions) has
//!   no component, as on Nexus;
//! - every other format: the native `name` and `version`.
//!
//! The component id is [`ids::encode`] of the repository and the smallest
//! native artifact id of the group (for raw: the artifact itself).

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusUser;
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::base_url::NexusBaseUrl;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::ids;
use crate::compat::nexus::system::webhooks;

use super::assets::{self, AssetRow, ListQuery, RepoFacts};

/// The coordinate a component is identified by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Coordinate {
    pub group: Option<String>,
    pub name: String,
    pub version: String,
}

/// Maven coordinates read from a repository path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MavenPath {
    pub group: String,
    pub artifact: String,
    pub version: String,
    pub extension: String,
    pub classifier: Option<String>,
}

/// The GAV (and classifier/extension) of a maven2 asset path; `None` for a
/// path that is no versioned artifact file (e.g. artifact-level metadata).
pub fn maven_coordinates(path: &str) -> Option<MavenPath> {
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    if segs.len() < 4 || segs.iter().any(|s| s.is_empty()) {
        return None;
    }
    let file = segs[segs.len() - 1];
    let version = segs[segs.len() - 2];
    let artifact = segs[segs.len() - 3];
    let group = segs[..segs.len() - 3].join(".");
    let stem = file.strip_prefix(&format!("{artifact}-"))?;
    // the version in the file name: itself, or a timestamped snapshot of it
    let rest = if let Some(r) = stem.strip_prefix(version) {
        r
    } else {
        let b = version.strip_suffix("-SNAPSHOT")?;
        let r = stem.strip_prefix(&format!("{b}-"))?;
        // <yyyymmdd.hhmmss>-<n>
        let (_, after) = r.split_once('-')?;
        let n_end = after
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after.len());
        &after[n_end..]
    };
    let (classifier, extension) = if let Some(r) = rest.strip_prefix('-') {
        let (c, e) = r.split_once('.')?;
        (Some(c.to_string()), e.to_string())
    } else {
        (None, rest.strip_prefix('.')?.to_string())
    };
    Some(MavenPath {
        group,
        artifact: artifact.to_string(),
        version: version.to_string(),
        extension,
        classifier,
    })
}

/// `(image, tag)` of a docker manifest asset `/v2/<image>/manifests/<tag>`;
/// a manifest stored under its digest is no component of its own.
pub fn docker_manifest(path: &str) -> Option<(&str, &str)> {
    let rest = path.trim_start_matches('/').strip_prefix("v2/")?;
    let (image, tag) = rest.rsplit_once("/manifests/")?;
    (!image.is_empty() && !tag.is_empty() && !tag.contains(':')).then_some((image, tag))
}

/// The component coordinate of an asset, `None` for a component-less asset.
pub fn coordinate(format: &str, row: &AssetRow) -> Option<Coordinate> {
    let path = row.nexus_path();
    match format {
        "raw" => {
            let dir = match path.rfind('/') {
                Some(0) | None => "/".to_string(),
                Some(i) => path[..i].to_string(),
            };
            Some(Coordinate {
                group: Some(dir),
                name: path,
                version: String::new(),
            })
        }
        "gitlfs" => Some(Coordinate {
            group: Some(String::new()),
            name: path,
            version: String::new(),
        }),
        "maven2" => {
            let m = maven_coordinates(&path)?;
            Some(Coordinate {
                group: Some(m.group),
                name: m.artifact,
                version: m.version,
            })
        }
        "apt" => {
            let (name, version, arch) = super::apt::deb_coordinate(&path)?;
            Some(Coordinate {
                group: Some(arch),
                name,
                version,
            })
        }
        "helm" if row.version.as_deref().unwrap_or("").is_empty() => {
            let (name, version) = super::helm::chart_coordinate(&path)?;
            Some(Coordinate {
                group: None,
                name,
                version,
            })
        }
        "npm" => {
            let (group, name) = super::npm_doc::component_name(&row.name);
            Some(Coordinate {
                group: Some(group),
                name,
                version: row.version.clone().unwrap_or_default(),
            })
        }
        "go" if row.attributes.is_some() => {
            let (name, version) = super::go_hosted::coordinate(&path)?;
            Some(Coordinate {
                group: Some(String::new()),
                name,
                version,
            })
        }
        "yum" if super::yum_hosted::architecture(row).is_some() => Some(Coordinate {
            group: super::yum_hosted::architecture(row),
            name: row.name.clone(),
            version: row.version.clone().unwrap_or_default(),
        }),
        "r" => Some(Coordinate {
            group: Some(super::r_hosted::component_group(&path)),
            name: row.name.clone(),
            version: row.version.clone().unwrap_or_default(),
        }),
        "docker" | "oci" => {
            let (image, tag) = docker_manifest(&path)?;
            Some(Coordinate {
                group: Some(String::new()),
                name: image.to_string(),
                version: tag.to_string(),
            })
        }
        _ => Some(Coordinate {
            group: None,
            name: row.name.clone(),
            version: row.version.clone().unwrap_or_default(),
        }),
    }
}

/// A component: its coordinate and the indexes of its assets in the row
/// list it was grouped from (in path order).
#[derive(Debug, Clone, PartialEq)]
pub struct Grouped {
    pub id: Uuid,
    pub coordinate: Coordinate,
    pub assets: Vec<usize>,
}

/// The components of `rows` in the order their first asset appears.
pub fn group(format: &str, rows: &[AssetRow]) -> Vec<Grouped> {
    let mut out: Vec<Grouped> = Vec::new();
    let mut at: std::collections::HashMap<Coordinate, usize> = Default::default();
    for (i, row) in rows.iter().enumerate() {
        let Some(c) = coordinate(format, row) else {
            continue;
        };
        if format == "raw" {
            out.push(Grouped {
                id: row.id,
                coordinate: c,
                assets: vec![i],
            });
            continue;
        }
        match at.get(&c) {
            Some(&k) => {
                let g = &mut out[k];
                g.id = g.id.min(row.id);
                g.assets.push(i);
            }
            None => {
                at.insert(c.clone(), out.len());
                out.push(Grouped {
                    id: row.id,
                    coordinate: c,
                    assets: vec![i],
                });
            }
        }
    }
    out
}

/// The component document (exactly seven keys).
pub fn render(
    base: &NexusBaseUrl,
    repo: &RepoFacts,
    rows: &[AssetRow],
    component: &Grouped,
) -> Value {
    let assets: Vec<Value> = component
        .assets
        .iter()
        .map(|&i| assets::render(base, repo, &rows[i]))
        .collect();
    json!({
        "id": ids::encode(&repo.name, component.id),
        "repository": repo.name,
        "format": repo.format,
        "group": component.coordinate.group,
        "name": component.coordinate.name,
        "version": component.coordinate.version,
        "assets": assets,
    })
}

/// Hashes the missing digests of the assets of `components` only.
async fn complete(
    state: &SharedState,
    r: &crate::compat::nexus::repos::handlers::Resolved,
    rows: &mut [AssetRow],
    components: &[Grouped],
) {
    for c in components {
        for &i in &c.assets {
            assets::complete(state, r, std::slice::from_mut(&mut rows[i])).await;
        }
    }
}

/// `GET /v1/components?repository=<name>[&continuationToken=]` (REQ-NEXUS-CONTENT-004).
pub async fn list(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    base: NexusBaseUrl,
    Query(q): Query<ListQuery>,
) -> Response {
    let (r, filter) = match assets::listed_repository(&state, &user, &authz, &q).await {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    let offset = match assets::offset_of(q.continuation_token.as_deref()) {
        Ok(o) => o,
        Err(e) => return e.into_response(),
    };
    let mut rows = match assets::nexus_rows(&state, &r).await {
        Ok(rows) => rows,
        Err(e) => return assets::db_err(e),
    };
    rows.retain(|a| filter.keeps(&r.format, &a.nexus_path()));
    let all = group(&r.format, &rows);
    let total = all.len();
    let slice: Vec<Grouped> = all.into_iter().skip(offset).take(assets::PAGE).collect();
    complete(&state, &r, &mut rows, &slice).await;
    let facts = RepoFacts::of(&r);
    let items = slice
        .iter()
        .map(|c| render(&base, &facts, &rows, c))
        .collect();
    Json(assets::page(items, offset, total)).into_response()
}

/// The component `id` of the caller's repository with its asset rows.
async fn find(
    state: &SharedState,
    r: &crate::compat::nexus::repos::handlers::Resolved,
    id: Uuid,
) -> Result<(Vec<AssetRow>, Grouped), Response> {
    let not_found = || NexusError::siesta(StatusCode::NOT_FOUND).into_response();
    let rows = if r.format == "raw" {
        match assets::nexus_row(state, r, id).await {
            Ok(Some(row)) => vec![row],
            Ok(None) => return Err(not_found()),
            Err(e) => return Err(assets::db_err(e)),
        }
    } else {
        assets::nexus_rows(state, r).await.map_err(assets::db_err)?
    };
    let found = group(&r.format, &rows).into_iter().find(|c| c.id == id);
    match found {
        Some(c) => Ok((rows, c)),
        None => Err(not_found()),
    }
}

/// `GET /v1/components/{id}` (REQ-NEXUS-CONTENT-005).
pub async fn get(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    base: NexusBaseUrl,
    Path(token): Path<String>,
) -> Response {
    let (r, id) = match assets::by_id(&state, &user, &authz, &token, "browse").await {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    let (mut rows, c) = match find(&state, &r, id).await {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    complete(&state, &r, &mut rows, std::slice::from_ref(&c)).await;
    Json(render(&base, &RepoFacts::of(&r), &rows, &c)).into_response()
}

/// `DELETE /v1/components/{id}` → `204`, with every asset of the component
/// (REQ-NEXUS-CONTENT-006).
pub async fn delete(
    State(state): State<SharedState>,
    user: NexusUser,
    Extension(authz): Extension<Authz>,
    Path(token): Path<String>,
) -> Response {
    let (r, id) = match assets::by_id(&state, &user, &authz, &token, "delete").await {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    let (rows, c) = match find(&state, &r, id).await {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    // A PyPI sidecar has no row of its own: it goes with its wheel.
    let targets: Vec<Uuid> = c
        .assets
        .iter()
        .map(|&i| rows[i].id)
        .filter(|id| !super::pypi::is_sidecar(*id))
        .collect();
    // The component events name it by its first asset.
    let named = c.assets.first().map(|&i| {
        let a = &rows[i];
        assets::asset_ref(&r, c.id, &a.path, a.storage_key.clone())
    });
    match assets::delete_rows(&state, &r, &user, &targets).await {
        Ok(()) => {
            if let Some(a) = named {
                webhooks::component_deleted(a);
            }
            StatusCode::NO_CONTENT.into_response()
        }
        Err(resp) => resp,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::nexus::content::assets::tests::{base, facts, row};

    fn rows(paths: &[&str]) -> Vec<AssetRow> {
        paths
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut r = row(p);
                r.id = Uuid::from_u128(100 - i as u128);
                r
            })
            .collect()
    }

    #[test]
    fn raw_files_are_their_own_components() {
        let rs = rows(&["dir/one.txt", "dir/two.txt", "top.txt"]);
        let g = group("raw", &rs);
        assert_eq!(g.len(), 3);
        assert_eq!(g[0].coordinate.name, "/dir/one.txt");
        assert_eq!(g[0].coordinate.group.as_deref(), Some("/dir"));
        assert_eq!(g[0].coordinate.version, "");
        assert_eq!(g[0].id, rs[0].id);
        assert_eq!(g[2].coordinate.group.as_deref(), Some("/"));
    }

    #[test]
    fn gitlfs_objects_are_named_by_their_path() {
        let oid = "ab".repeat(32);
        let rs = rows(&[oid.as_str()]);
        let g = group("gitlfs", &rs);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].coordinate.name, format!("/{oid}"));
        assert_eq!(g[0].coordinate.group.as_deref(), Some(""));
        assert_eq!(g[0].coordinate.version, "");
    }

    #[test]
    fn a_component_document_has_exactly_seven_keys() {
        let rs = rows(&["dir/one.txt"]);
        let g = group("raw", &rs);
        let doc = render(&base(), &facts("raw"), &rs, &g[0]);
        let mut keys: Vec<_> = doc.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "assets",
                "format",
                "group",
                "id",
                "name",
                "repository",
                "version"
            ]
        );
        assert_eq!(doc["assets"][0]["path"], "/dir/one.txt");
        assert_eq!(doc["id"], doc["assets"][0]["id"]);
    }

    #[test]
    fn maven_assets_group_by_gav_and_metadata_has_no_component() {
        let rs = rows(&[
            "org/ex/lib/1.0/lib-1.0.jar",
            "org/ex/lib/1.0/lib-1.0.pom",
            "org/ex/lib/1.0/lib-1.0-sources.jar",
            "org/ex/lib/2.0/lib-2.0.jar",
            "org/ex/lib/maven-metadata.xml",
        ]);
        let g = group("maven2", &rs);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].assets, vec![0, 1, 2]);
        assert_eq!(g[0].coordinate.group.as_deref(), Some("org.ex"));
        assert_eq!(g[0].coordinate.name, "lib");
        assert_eq!(g[0].coordinate.version, "1.0");
        // the smallest native id names the component
        assert_eq!(g[0].id, rs[2].id);
    }

    #[test]
    fn maven_paths_parse_classifiers_and_snapshots() {
        let m = maven_coordinates("/a/b/x/1.0-SNAPSHOT/x-1.0-20261123.101112-3-tests.jar").unwrap();
        assert_eq!(m.version, "1.0-SNAPSHOT");
        assert_eq!(m.classifier.as_deref(), Some("tests"));
        assert_eq!(m.extension, "jar");
        let m = maven_coordinates("/a/x/1.0/x-1.0.jar.sha1").unwrap();
        assert_eq!(m.extension, "jar.sha1");
        assert_eq!(m.classifier, None);
        assert_eq!(maven_coordinates("/a/x/1.0/other-1.0.jar"), None);
        assert_eq!(maven_coordinates("/x/1.0/x-1.0.jar"), None);
    }

    #[test]
    fn apt_packages_are_name_version_and_architecture() {
        let rs = rows(&[
            "dists/d/Release",
            "dists/d/main/binary-amd64/Packages",
            "pool/main/e/ephello/ephello_1.0_all.deb",
        ]);
        let g = group("apt", &rs);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].coordinate.name, "ephello");
        assert_eq!(g[0].coordinate.version, "1.0");
        assert_eq!(g[0].coordinate.group.as_deref(), Some("all"));
        assert_eq!(g[0].assets, vec![2]);
    }

    #[test]
    fn docker_manifests_are_image_and_tag() {
        let rs = rows(&["v2/ep/img/manifests/v1", "v2/ep/img/manifests/sha256:ab"]);
        let g = group("docker", &rs);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].coordinate.name, "ep/img");
        assert_eq!(g[0].coordinate.version, "v1");
        assert_eq!(docker_manifest("/v2/x/blobs/sha256:a"), None);
    }

    #[test]
    fn other_formats_use_the_native_name_and_version() {
        let mut rs = rows(&["pkg/a-1.0.tgz", "pkg/a-1.0.tgz.sig"]);
        for r in &mut rs {
            r.name = "a".into();
            r.version = Some("1.0".into());
        }
        let g = group("pypi", &rs);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].coordinate.group, None);
        assert_eq!(g[0].assets.len(), 2);
        let mut rs = rows(&["@ep/a/1.0/a-1.0.tgz"]);
        rs[0].name = "@ep/a".into();
        rs[0].version = Some("1.0".into());
        let g = group("npm", &rs);
        assert_eq!(g[0].coordinate.group.as_deref(), Some("ep"));
        assert_eq!(g[0].coordinate.name, "a");
    }
}
