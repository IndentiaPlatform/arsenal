//! The OneModel schema (`POST /onemodel/api/v1/graphql`) and its resolver.
//!
//! Root `Query.storedPackages` (REQ-INTEGRATIONS-022..027). Field names and
//! argument names follow the original's `storedPackages` namespace; only the
//! observed subset is modelled.

use std::sync::{Arc, LazyLock};

use futures::future::BoxFuture;
use futures::FutureExt;
use serde_json::{json, Map, Value};

use super::exec::{
    a, arg_object, arg_str, f, page, ArgDef, Connection, FieldError, Out, Resolver, Schema, PAGING,
};
use super::stored_packages::{
    self as sp, exact, latest, missing_package, package_where, repository_package_type,
    version_where, Art, Loc, Pkg, Store, Ver,
};
use super::{evidence, release_bundles};

/// Page size when `first` is absent, and the largest one allowed.
const DEFAULT_PAGE: usize = 10;
const MAX_PAGE: i64 = 50;

const SEARCH_ARGS: [ArgDef; 3] = [a("where", "StoredPackageWhereInput!"), PAGING[0], PAGING[1]];
const VERSION_SEARCH_ARGS: [ArgDef; 3] = [
    a("where", "StoredPackageVersionWhereInput!"),
    PAGING[0],
    PAGING[1],
];
const ARTIFACT_SEARCH_ARGS: [ArgDef; 3] = [
    a("where", "StoredPackageArtifactWhereInput!"),
    PAGING[0],
    PAGING[1],
];
const GET_PACKAGE_ARGS: [ArgDef; 3] = [
    a("name", "String!"),
    a("type", "String"),
    a("repositoryPackageType", "String"),
];
const GET_VERSION_ARGS: [ArgDef; 4] = [
    a("name", "String!"),
    a("type", "String"),
    a("repositoryPackageType", "String"),
    a("version", "String!"),
];
const GET_LOCATION_ARGS: [ArgDef; 5] = [
    a("name", "String!"),
    a("type", "String"),
    a("repositoryPackageType", "String"),
    a("version", "String!"),
    a("repositoryKey", "String!"),
];

/// The OneModel schema.
pub static ONEMODEL: LazyLock<Schema> = LazyLock::new(|| {
    let mut s = Schema::new("Query");
    s.add(
        "Query",
        &[
            f("evidence", "EvidenceQueries!", &[]),
            f("releaseBundleVersion", "ReleaseBundleVersionQueries!", &[]),
            f("storedPackages", "StoredPackagesQuery!", &[]),
        ],
    );
    evidence::add_types(&mut s);
    release_bundles::add_types(&mut s);
    s.add(
        "StoredPackagesQuery",
        &[
            f("searchPackages", "StoredPackageConnection!", &SEARCH_ARGS),
            f("getPackage", "StoredPackage", &GET_PACKAGE_ARGS),
            f(
                "searchPackageVersions",
                "StoredPackageVersionConnection!",
                &VERSION_SEARCH_ARGS,
            ),
            f(
                "getPackageVersion",
                "StoredPackageVersion",
                &GET_VERSION_ARGS,
            ),
            f(
                "getPackageVersionLocation",
                "StoredPackageVersionLocation",
                &GET_LOCATION_ARGS,
            ),
            f(
                "searchPackageArtifacts",
                "StoredPackageArtifactConnection!",
                &ARTIFACT_SEARCH_ARGS,
            ),
        ],
    );
    s.add(
        "StoredPackage",
        &[
            f("name", "String!", &[]),
            f("type", "String!", &[]),
            f("repositoryPackageType", "String!", &[]),
            f("description", "String", &[]),
            f("created", "Date", &[]),
            f("modified", "Date", &[]),
            f("latestVersionName", "String", &[]),
            f("versionsCount", "Int!", &[]),
            f(
                "versionsConnection",
                "StoredPackageVersionConnection!",
                &PAGING,
            ),
        ],
    );
    s.add(
        "StoredPackageVersion",
        &[
            f("version", "String!", &[]),
            f("size", "Int", &[]),
            f("created", "Date", &[]),
            f("modified", "Date", &[]),
            f("package", "StoredPackage!", &[]),
            f("locationsCount", "Int!", &[]),
            f(
                "locationsConnection",
                "StoredPackageVersionLocationConnection!",
                &PAGING,
            ),
        ],
    );
    s.add(
        "StoredPackageVersionLocation",
        &[
            f("repositoryKey", "String!", &[]),
            f("repositoryType", "String!", &[]),
            f("leadArtifactPath", "String", &[]),
            f("leadArtifact", "StoredPackageArtifact", &[]),
        ],
    );
    s.add(
        "StoredPackageArtifact",
        &[
            f("name", "String!", &[]),
            f("path", "String!", &[]),
            f("sha256", "String!", &[]),
            f("sha1", "String", &[]),
            f("md5", "String", &[]),
            f("size", "Int!", &[]),
            f("mimeType", "String", &[]),
        ],
    );
    s.add_connection(
        "StoredPackageConnection",
        "[StoredPackageEdge!]!",
        "StoredPackage!",
    );
    s.add_connection(
        "StoredPackageVersionConnection",
        "[StoredPackageVersionEdge!]!",
        "StoredPackageVersion!",
    );
    s.add_connection(
        "StoredPackageVersionLocationConnection",
        "[StoredPackageVersionLocationEdge!]!",
        "StoredPackageVersionLocation!",
    );
    s.add_connection(
        "StoredPackageArtifactConnection",
        "[StoredPackageArtifactEdge!]!",
        "StoredPackageArtifact!",
    );
    s
});

/// The objects of the OneModel schema.
pub enum Obj {
    Query,
    Evidence,
    ReleaseBundles,
    StoredPackages,
    Package(Arc<Pkg>),
    Version(Ver),
    Location(Loc),
    Artifact(Art),
}

/// The OneModel resolver for one caller.
pub struct OneModel {
    pub store: Store,
}

fn date(d: Option<chrono::DateTime<chrono::Utc>>) -> Value {
    d.map_or(Value::Null, |d| {
        Value::String(d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    })
}

fn paged<O>(all: Vec<O>, args: &Map<String, Value>) -> Result<Out<O>, FieldError> {
    Ok(Out::Connection(Connection::page(
        all,
        page(args, DEFAULT_PAGE, MAX_PAGE)?,
    )))
}

impl OneModel {
    async fn package_versions(&self, pkg: &Arc<Pkg>) -> Result<Vec<Ver>, FieldError> {
        self.store.versions(std::slice::from_ref(pkg)).await
    }

    /// The package named by `name` + `type`/`repositoryPackageType`.
    async fn get_package(&self, args: &Map<String, Value>) -> Result<Arc<Pkg>, FieldError> {
        let name = arg_str(args, "name").unwrap_or_default();
        self.store
            .packages(&exact(args))
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| {
                missing_package(
                    name,
                    arg_str(args, "type"),
                    arg_str(args, "repositoryPackageType"),
                )
            })
    }

    async fn get_version(&self, args: &Map<String, Value>) -> Result<Ver, FieldError> {
        let pkg = self.get_package(args).await?;
        let version = arg_str(args, "version").unwrap_or_default();
        self.package_versions(&pkg)
            .await?
            .into_iter()
            .find(|v| v.version == version)
            .ok_or_else(|| {
                FieldError::new(format!(
                    "no package version found for name: {}, version: {version}",
                    pkg.name
                ))
                .service(sp::SERVICE)
            })
    }

    /// `evidence.*`: no evidence is stored, so a readable repository has
    /// none and an unknown or unreadable one is not found.
    async fn evidence(
        &self,
        field: &str,
        args: &Map<String, Value>,
    ) -> Result<Out<Obj>, FieldError> {
        match field {
            "searchEvidence" => {
                if let Some(key) = evidence::subject_repository(args)? {
                    if !self.store.repository_readable(&key).await? {
                        return Err(evidence::missing_repository(&key));
                    }
                }
                Ok(Out::Connection(evidence::search(args)))
            }
            "getEvidence" => Err(evidence::missing_evidence(args)),
            _ => Ok(Out::null()),
        }
    }

    async fn stored_packages(
        &self,
        field: &str,
        args: &Map<String, Value>,
    ) -> Result<Out<Obj>, FieldError> {
        Ok(match field {
            "searchPackages" => {
                let filter = package_where(args)?;
                let p = page(args, DEFAULT_PAGE, MAX_PAGE)?;
                let pkgs = self.store.packages(&filter).await?;
                Out::Connection(Connection::page(
                    pkgs.into_iter().map(Obj::Package).collect(),
                    p,
                ))
            }
            "getPackage" => Out::Object(Obj::Package(self.get_package(args).await?)),
            "searchPackageVersions" => {
                let (pf, vf) = version_where(args)?;
                let p = page(args, DEFAULT_PAGE, MAX_PAGE)?;
                let pkgs = self.store.packages(&pf).await?;
                let versions = self.store.versions(&pkgs).await?;
                let all = versions
                    .into_iter()
                    .filter(|v| vf.admits(&v.version))
                    .map(Obj::Version)
                    .collect();
                Out::Connection(Connection::page(all, p))
            }
            "getPackageVersion" => Out::Object(Obj::Version(self.get_version(args).await?)),
            "getPackageVersionLocation" => {
                let ver = self.get_version(args).await?;
                let key = arg_str(args, "repositoryKey").unwrap_or_default();
                let loc = ver.locations().into_iter().find(|l| l.repo_key == key).ok_or_else(|| {
                    FieldError::new(format!(
                        "no package version location found for name: {}, version: {}, repositoryKey: {key}",
                        ver.pkg.name, ver.version
                    ))
                    .service(sp::SERVICE)
                })?;
                Out::Object(Obj::Location(loc))
            }
            "searchPackageArtifacts" => {
                let w = arg_object(
                    args,
                    "where",
                    "StoredPackageArtifactWhereInput",
                    &sp::ARTIFACT_WHERE,
                )?;
                let p = page(args, DEFAULT_PAGE, MAX_PAGE)?;
                let s = |k| w.and_then(|w| w.get(k)).and_then(Value::as_str);
                let arts = self.store.artifacts(s("sha256"), s("name")).await?;
                Out::Connection(Connection::page(
                    arts.into_iter().map(Obj::Artifact).collect(),
                    p,
                ))
            }
            _ => Out::null(),
        })
    }

    async fn package(
        &self,
        pkg: &Arc<Pkg>,
        field: &str,
        args: &Map<String, Value>,
    ) -> Result<Out<Obj>, FieldError> {
        Ok(match field {
            "name" => Out::Value(json!(pkg.name)),
            "type" => Out::Value(json!(pkg.ty)),
            "repositoryPackageType" => Out::Value(json!(repository_package_type(pkg.ty))),
            "description" => Out::Value(json!(pkg.description())),
            "created" => Out::Value(date(pkg.created())),
            "modified" => Out::Value(date(pkg.modified())),
            "latestVersionName" => {
                let vs = self.package_versions(pkg).await?;
                Out::Value(json!(latest(&vs).map(|v| v.version.clone())))
            }
            "versionsCount" => Out::Value(json!(self.package_versions(pkg).await?.len())),
            "versionsConnection" => {
                let p = page(args, DEFAULT_PAGE, MAX_PAGE)?;
                let vs = self.package_versions(pkg).await?;
                Out::Connection(Connection::page(
                    vs.into_iter().map(Obj::Version).collect(),
                    p,
                ))
            }
            _ => Out::null(),
        })
    }

    async fn version(
        &self,
        ver: &Ver,
        field: &str,
        args: &Map<String, Value>,
    ) -> Result<Out<Obj>, FieldError> {
        Ok(match field {
            "version" => Out::Value(json!(ver.version)),
            "size" => Out::Value(json!(ver.size())),
            "created" => Out::Value(date(ver.created())),
            "modified" => Out::Value(date(ver.modified())),
            "package" => Out::Object(Obj::Package(ver.pkg.clone())),
            "locationsCount" => Out::Value(json!(ver.locations().len())),
            "locationsConnection" => paged(
                ver.locations().into_iter().map(Obj::Location).collect(),
                args,
            )?,
            _ => Out::null(),
        })
    }

    async fn location(&self, loc: &Loc, field: &str) -> Result<Out<Obj>, FieldError> {
        Ok(match field {
            "repositoryKey" => Out::Value(json!(loc.repo_key)),
            "repositoryType" => Out::Value(json!(loc.repo_type)),
            "leadArtifactPath" => {
                Out::Value(json!(self.store.lead_artifact(loc).await?.map(|a| a.path)))
            }
            "leadArtifact" => Out::opt(self.store.lead_artifact(loc).await?.map(Obj::Artifact)),
            _ => Out::null(),
        })
    }
}

fn artifact(art: &Art, field: &str) -> Out<Obj> {
    Out::Value(match field {
        "name" => json!(art.name()),
        "path" => json!(art.path),
        "sha256" => json!(art.sha256),
        "sha1" => json!(art.sha1),
        "md5" => json!(art.md5),
        "size" => json!(art.size),
        "mimeType" => json!(art.mime),
        _ => Value::Null,
    })
}

impl Resolver for OneModel {
    type Obj = Obj;

    fn type_name(&self, obj: &Obj) -> &'static str {
        match obj {
            Obj::Query => "Query",
            Obj::Evidence => "EvidenceQueries",
            Obj::ReleaseBundles => "ReleaseBundleVersionQueries",
            Obj::StoredPackages => "StoredPackagesQuery",
            Obj::Package(_) => "StoredPackage",
            Obj::Version(_) => "StoredPackageVersion",
            Obj::Location(_) => "StoredPackageVersionLocation",
            Obj::Artifact(_) => "StoredPackageArtifact",
        }
    }

    fn resolve<'a>(
        &'a self,
        obj: &'a Obj,
        field: &'a str,
        args: &'a Map<String, Value>,
    ) -> BoxFuture<'a, Result<Out<Obj>, FieldError>> {
        async move {
            match obj {
                Obj::Query => Ok(match field {
                    "evidence" => Out::Object(Obj::Evidence),
                    "releaseBundleVersion" => Out::Object(Obj::ReleaseBundles),
                    "storedPackages" => Out::Object(Obj::StoredPackages),
                    _ => Out::null(),
                }),
                Obj::Evidence => self.evidence(field, args).await,
                Obj::ReleaseBundles => Ok(match field {
                    "getVersion" => return Err(release_bundles::missing_version(args)),
                    _ => Out::null(),
                }),
                Obj::StoredPackages => self.stored_packages(field, args).await,
                Obj::Package(p) => self.package(p, field, args).await,
                Obj::Version(v) => self.version(v, field, args).await,
                Obj::Location(l) => self.location(l, field).await,
                Obj::Artifact(a) => Ok(artifact(a, field)),
            }
        }
        .boxed()
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_declares_the_observed_fields() {
        let s = &*ONEMODEL;
        assert_eq!(s.query, "Query");
        for ty in [
            "StoredPackagesQuery",
            "StoredPackage",
            "StoredPackageVersion",
            "StoredPackageVersionLocation",
            "StoredPackageArtifact",
            "StoredPackageConnection",
            "StoredPackageEdge",
            "PageInfo",
        ] {
            assert!(s.types.contains_key(ty), "{ty}");
        }
        let sp = &s.types["StoredPackagesQuery"];
        let search = sp
            .fields
            .iter()
            .find(|f| f.name == "searchPackages")
            .unwrap();
        assert!(search
            .args
            .iter()
            .any(|a| a.name == "where" && a.ty.ends_with('!')));
    }

    #[test]
    fn artifact_fields() {
        let art = Art {
            path: "p/-/p-1.0.0.tgz".into(),
            sha256: "abc".into(),
            sha1: None,
            md5: None,
            size: 462,
            mime: "application/gzip".into(),
        };
        assert!(matches!(artifact(&art, "name"), Out::Value(v) if v == "p-1.0.0.tgz"));
        assert!(matches!(artifact(&art, "size"), Out::Value(v) if v == 462));
        assert!(matches!(artifact(&art, "sha1"), Out::Value(Value::Null)));
    }
}
