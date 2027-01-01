//! Operational risk (plan task 6.2; REQ-XRAY-DATA-042, REQ-XRAY-POLICIES-
//! 069/070): how old, superseded and maintained a component version is.
//!
//! JFrog's operational-risk data is not available, so the facts come from the
//! package's public registry metadata (npm packument, PyPI JSON), cached in
//! `compat_xr_pkg_meta` for a day. [`assess`] turns them into the row fields
//! (`risk`, `risk_reason`, `released`, `latest_version`, `newer_versions`,
//! `cadence`, `is_eol`) and into the [`OpRisk`] the policy evaluation reads.
//! The risk level is our own rule, documented on [`assess`].

use std::collections::HashMap;
use std::sync::OnceLock;

use arsenal_store::StorePool;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::compat::scan::evaluate::OpRisk;
use crate::compat::scan::view::ComponentView;

/// How long registry metadata is reused.
pub const CACHE_HOURS: i64 = 24;

/// One published version of a package.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub released: Option<DateTime<Utc>>,
    /// Deprecated (npm) or yanked (PyPI).
    pub deprecated: bool,
}

/// The registry facts of a package, in publication order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PkgMeta {
    pub latest: Option<String>,
    pub versions: Vec<Release>,
}

fn time(v: Option<&Value>) -> Option<DateTime<Utc>> {
    v.and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Utc))
}

fn sorted(mut versions: Vec<Release>) -> Vec<Release> {
    versions.sort_by_key(|a| a.released);
    versions
}

/// The facts of an npm packument (`GET <registry>/<name>`).
pub fn parse_npm(doc: &Value) -> PkgMeta {
    let times = doc.get("time");
    let versions = doc
        .get("versions")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(v, body)| Release {
                    version: v.clone(),
                    released: time(times.and_then(|t| t.get(v))),
                    deprecated: body.get("deprecated").is_some_and(|d| {
                        d.as_str().is_some_and(|s| !s.is_empty()) || d.as_bool() == Some(true)
                    }),
                })
                .collect()
        })
        .unwrap_or_default();
    PkgMeta {
        latest: doc
            .pointer("/dist-tags/latest")
            .and_then(Value::as_str)
            .map(str::to_string),
        versions: sorted(versions),
    }
}

/// The facts of a PyPI project (`GET <pypi>/<name>/json`).
pub fn parse_pypi(doc: &Value) -> PkgMeta {
    let versions = doc
        .get("releases")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(v, files)| {
                    let files = files.as_array()?;
                    let first = files
                        .iter()
                        .filter_map(|f| time(f.get("upload_time_iso_8601")))
                        .min();
                    Some(Release {
                        version: v.clone(),
                        released: first,
                        deprecated: !files.is_empty()
                            && files
                                .iter()
                                .all(|f| f.get("yanked").and_then(Value::as_bool) == Some(true)),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    PkgMeta {
        latest: doc
            .pointer("/info/version")
            .and_then(Value::as_str)
            .map(str::to_string),
        versions: sorted(versions),
    }
}

/// Whether a version is a pre-release (`1.0.0-rc.1`, PyPI `1.0a1`/`1.0.dev1`).
pub fn is_prerelease(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    l.contains('-')
        || l.split(|c: char| c.is_ascii_digit() || c == '.')
            .any(|p| matches!(p, "a" | "b" | "rc" | "c" | "dev" | "alpha" | "beta" | "pre"))
}

/// The operational risk of one component version.
#[derive(Debug, Clone, PartialEq)]
pub struct Assessment {
    /// `High`, `Medium`, `Low` or `None`.
    pub risk: &'static str,
    pub risk_reason: String,
    pub version: String,
    pub latest_version: String,
    pub released: Option<DateTime<Utc>>,
    pub newer_versions: i64,
    /// Stable releases per year over the package's lifetime.
    pub cadence: f64,
    pub is_eol: bool,
    /// Months since the version was released.
    pub age_months: Option<f64>,
}

fn months_between(from: DateTime<Utc>, to: DateTime<Utc>) -> f64 {
    (to - from).num_days() as f64 / 30.44
}

/// The assessment of `version`, `None` when the registry does not list it.
///
/// The risk adds one point for each of: released 24 months ago or more
/// (two points from 60 months), three or more newer stable releases, fewer
/// than one stable release per year; a deprecated (EOL) version is `High`.
/// 0 points is `None`, 1 `Low`, 2 `Medium`, 3 and more `High`.
pub fn assess(meta: &PkgMeta, version: &str, now: DateTime<Utc>) -> Option<Assessment> {
    let this = meta.versions.iter().find(|r| r.version == version)?;
    let stable: Vec<&Release> = meta
        .versions
        .iter()
        .filter(|r| !is_prerelease(&r.version))
        .collect();
    let newer = match this.released {
        Some(t) => stable
            .iter()
            .filter(|r| r.released.is_some_and(|x| x > t))
            .count(),
        None => {
            let pos = stable.iter().position(|r| r.version == version);
            pos.map_or(0, |p| stable.len() - p - 1)
        }
    } as i64;
    let times: Vec<DateTime<Utc>> = stable.iter().filter_map(|r| r.released).collect();
    let cadence = match (times.iter().min(), times.iter().max()) {
        (Some(first), Some(last)) if last > first => {
            let years = (*last - *first).num_days() as f64 / 365.25;
            ((stable.len() as f64 / years.max(1.0 / 12.0)) * 100.0).round() / 100.0
        }
        _ => stable.len() as f64,
    };
    let age = this.released.map(|t| months_between(t, now));
    let mut points = 0;
    let mut reasons: Vec<String> = Vec::new();
    if this.deprecated {
        points += 3;
        reasons.push("The component version is deprecated".into());
    }
    if let Some(m) = age {
        if m >= 24.0 {
            points += if m >= 60.0 { 2 } else { 1 };
            reasons.push(format!(
                "The component version was released {} months ago",
                m.floor() as i64
            ));
        }
    }
    if newer >= 3 {
        points += 1;
        reasons.push(format!("There are {newer} newer versions"));
    }
    if cadence < 1.0 {
        points += 1;
        reasons.push("The package is released less than once a year".into());
    }
    let risk = match points {
        0 => "None",
        1 => "Low",
        2 => "Medium",
        _ => "High",
    };
    Some(Assessment {
        risk,
        risk_reason: reasons.join("; "),
        version: version.to_string(),
        latest_version: meta.latest.clone().unwrap_or_else(|| version.to_string()),
        released: this.released,
        newer_versions: newer,
        cadence,
        is_eol: this.deprecated,
        age_months: age,
    })
}

impl Assessment {
    /// What the policy evaluation reads.
    pub fn op_risk(&self) -> OpRisk {
        OpRisk {
            risk: (self.risk != "None").then(|| self.risk.to_string()),
            is_eol: Some(self.is_eol),
            released_months: self.age_months,
            newer_versions: Some(self.newer_versions),
            cadence_per_year: Some(self.cadence),
            commits: None,
            committers: None,
        }
    }

    /// The operational-risk fields of a report row.
    pub fn fields(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("risk".into(), json!(self.risk));
        m.insert("risk_reason".into(), json!(self.risk_reason));
        m.insert("version".into(), json!(self.version));
        m.insert("latest_version".into(), json!(self.latest_version));
        m.insert("newer_versions".into(), json!(self.newer_versions));
        m.insert("cadence".into(), json!(self.cadence));
        m.insert("is_eol".into(), json!(self.is_eol));
        m.insert(
            "released".into(),
            json!(self
                .released
                .map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, true))
                .unwrap_or_default()),
        );
        m
    }
}

// ---------------------------------------------------------------------------
// Registries
// ---------------------------------------------------------------------------

/// The registries metadata is read from (`COMPAT_XR_NPM_REGISTRY`,
/// `COMPAT_XR_PYPI_URL`; an empty URL switches a registry off).
#[derive(Clone)]
pub struct Registries {
    pub http: reqwest::Client,
    pub npm: String,
    pub pypi: String,
}

impl Registries {
    pub fn from_env() -> Self {
        let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
        Self::new(
            var("COMPAT_XR_NPM_REGISTRY", "https://registry.npmjs.org"),
            var("COMPAT_XR_PYPI_URL", "https://pypi.org/pypi"),
        )
    }

    pub fn new(npm: String, pypi: String) -> Self {
        Self {
            http: crate::services::http_client::base_client_builder()
                .timeout(std::time::Duration::from_secs(20))
                .user_agent("arsenal-xray/1.0")
                .build()
                .unwrap_or_default(),
            npm: npm.trim_end_matches('/').to_string(),
            pypi: pypi.trim_end_matches('/').to_string(),
        }
    }

    /// The metadata URL of a package, `None` for unsupported types.
    pub fn url(&self, pkg_type: &str, name: &str) -> Option<String> {
        match pkg_type {
            "npm" if !self.npm.is_empty() => {
                Some(format!("{}/{}", self.npm, name.replace('/', "%2F")))
            }
            "pypi" if !self.pypi.is_empty() => Some(format!("{}/{}/json", self.pypi, name)),
            _ => None,
        }
    }

    /// The registry facts of a package: `Ok(None)` when the registry does not
    /// know it, `Err` when it could not be asked.
    pub async fn fetch(&self, pkg_type: &str, name: &str) -> Result<Option<PkgMeta>, String> {
        let url = self.url(pkg_type, name).ok_or("unsupported")?;
        let resp = self
            .http
            .get(&url)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Err(format!("{url}: {}", resp.status()));
        }
        let doc: Value = resp.json().await.map_err(|e| e.to_string())?;
        Ok(Some(match pkg_type {
            "npm" => parse_npm(&doc),
            _ => parse_pypi(&doc),
        }))
    }
}

fn registries() -> &'static Registries {
    static R: OnceLock<Registries> = OnceLock::new();
    R.get_or_init(Registries::from_env)
}

/// The registry type, name and version of a component id
/// (`npm://lodash:4.17.15` → `npm`, `lodash`, `4.17.15`).
pub fn coordinates(component_id: &str) -> Option<(&'static str, String, String)> {
    let (scheme, rest) = component_id.split_once("://")?;
    let pkg_type = match scheme {
        "npm" => "npm",
        "pypi" => "pypi",
        _ => return None,
    };
    let (name, version) = rest.rsplit_once(':')?;
    (!name.is_empty() && !version.is_empty())
        .then(|| (pkg_type, name.to_string(), version.to_string()))
}

/// The registry facts of a package, from the cache when fresh. A failed
/// fetch falls back to stale cached facts and is not stored.
pub async fn meta(
    db: &StorePool,
    regs: &Registries,
    pkg_type: &str,
    name: &str,
) -> arsenal_store::Result<Option<PkgMeta>> {
    let cached: Option<(Option<Value>, bool)> = arsenal_store::query_as(
        "SELECT doc, fetched_at > now() - make_interval(hours => $3::int) \
         FROM compat_xr_pkg_meta WHERE pkg_type = $1 AND name = $2",
    )
    .bind(pkg_type)
    .bind(name)
    .bind(CACHE_HOURS as i32)
    .fetch_optional(db)
    .await?;
    let decode = |d: Option<Value>| d.and_then(|d| serde_json::from_value::<PkgMeta>(d).ok());
    if let Some((doc, true)) = cached {
        return Ok(decode(doc));
    }
    match regs.fetch(pkg_type, name).await {
        Ok(found) => {
            let doc = found.as_ref().and_then(|m| serde_json::to_value(m).ok());
            arsenal_store::query(
                "INSERT INTO compat_xr_pkg_meta (pkg_type, name, doc, fetched_at) \
                 VALUES ($1, $2, $3, now()) ON CONFLICT (pkg_type, name) \
                 DO UPDATE SET doc = EXCLUDED.doc, fetched_at = now()",
            )
            .bind(pkg_type)
            .bind(name)
            .bind(doc)
            .execute(db)
            .await?;
            Ok(found)
        }
        Err(e) => {
            tracing::debug!(error = %e, pkg_type, name, "compat xray: registry metadata unavailable");
            Ok(cached.and_then(|(doc, _)| decode(doc)))
        }
    }
}

/// The assessments of `components` that a registry knows, by component id.
pub async fn assessments_with(
    db: &StorePool,
    regs: &Registries,
    components: &[ComponentView],
) -> arsenal_store::Result<HashMap<String, Assessment>> {
    let now = Utc::now();
    let mut out = HashMap::new();
    for c in components {
        let Some((pkg_type, name, version)) = coordinates(&c.component_id) else {
            continue;
        };
        if let Some(m) = meta(db, regs, pkg_type, &name).await? {
            if let Some(a) = assess(&m, &version, now) {
                out.insert(c.component_id.clone(), a);
            }
        }
    }
    Ok(out)
}

/// [`assessments_with`] against the configured registries.
pub async fn assessments(
    db: &StorePool,
    components: &[ComponentView],
) -> arsenal_store::Result<HashMap<String, Assessment>> {
    assessments_with(db, registries(), components).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests;
