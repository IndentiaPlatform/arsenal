//! Promotion target planning (task 4.1, REQ-LIFECYCLE-020, 039, 046).
//!
//! Pure: given the target stage, the lifecycle it must belong to, the
//! repositories assigned to that stage and the package types of the version,
//! pick the repositories a promotion writes into, grouped per package type.
//!
//! - A stage that is not part of the lifecycle answers `400`.
//! - An `included_repository_keys` entry that is not one of the stage's
//!   repositories answers `400`.
//! - With no included keys, every stage repository except the excluded ones
//!   is a target.
//! - Each package type of the version gets the targets of that type; a type
//!   without one makes `is_missing_target_repositories` true.

use serde_json::{json, Value};

use crate::compat::lifecycle::lifecycles::LifecycleStage;

/// A repository assigned to the stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageRepo {
    pub key: String,
    pub package_type: String,
}

/// What a plan is made from.
#[derive(Debug, Clone, Copy)]
pub struct PlanInput<'a> {
    pub stage: &'a str,
    pub lifecycle: &'a [LifecycleStage],
    pub stage_repos: &'a [StageRepo],
    pub included: &'a [String],
    pub excluded: &'a [String],
    /// Package types of the version's files (duplicates allowed).
    pub package_types: &'a [String],
}

/// The targets of one package type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub package_type: String,
    pub repository_keys: Vec<String>,
}

/// The repositories a promotion lands in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The stage name as the lifecycle spells it.
    pub stage: String,
    pub groups: Vec<Group>,
    /// The repositories receiving files, in stage order, deduplicated.
    pub included: Vec<String>,
    /// The excluded keys as given.
    pub excluded: Vec<String>,
    pub missing_targets: bool,
    /// The stage is the lifecycle's release stage (`PROD`).
    pub release: bool,
}

/// Why a plan cannot be made. Every case is a `400`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    StageNotInLifecycle(String),
    RepositoryNotInStage { repository: String, stage: String },
}

impl PlanError {
    pub fn message(&self) -> String {
        match self {
            Self::StageNotInLifecycle(s) => {
                format!("Stage '{s}' does not exist or is not part of the lifecycle")
            }
            Self::RepositoryNotInStage { repository, stage } => {
                format!("Repository '{repository}' is not assigned to stage '{stage}'")
            }
        }
    }
}

/// The lifecycle stage named `stage` (ignoring case).
pub fn lifecycle_stage<'a>(lifecycle: &'a [LifecycleStage], stage: &str) -> Option<&'a str> {
    lifecycle
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(stage))
        .map(|s| s.name.as_str())
}

fn distinct(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for i in items {
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out
}

/// Plan a promotion (or answer which repositories it would use).
pub fn plan(input: PlanInput<'_>) -> Result<Plan, PlanError> {
    let stage = lifecycle_stage(input.lifecycle, input.stage)
        .ok_or_else(|| PlanError::StageNotInLifecycle(input.stage.to_string()))?
        .to_string();
    let release = input
        .lifecycle
        .iter()
        .any(|s| s.name == stage && s.category == "release");
    for key in input.included {
        if !input.stage_repos.iter().any(|r| &r.key == key) {
            return Err(PlanError::RepositoryNotInStage {
                repository: key.clone(),
                stage,
            });
        }
    }
    let candidates: Vec<&StageRepo> = input
        .stage_repos
        .iter()
        .filter(|r| {
            if input.included.is_empty() {
                !input.excluded.contains(&r.key)
            } else {
                input.included.contains(&r.key)
            }
        })
        .collect();
    let groups: Vec<Group> = distinct(input.package_types.iter().cloned())
        .into_iter()
        .map(|package_type| Group {
            repository_keys: candidates
                .iter()
                .filter(|r| r.package_type.eq_ignore_ascii_case(&package_type))
                .map(|r| r.key.clone())
                .collect(),
            package_type,
        })
        .collect();
    let missing_targets = groups.iter().any(|g| g.repository_keys.is_empty());
    let included = distinct(
        candidates
            .iter()
            .filter(|r| groups.iter().any(|g| g.repository_keys.contains(&r.key)))
            .map(|r| r.key.clone()),
    );
    Ok(Plan {
        stage,
        groups,
        included,
        excluded: input.excluded.to_vec(),
        missing_targets,
        release,
    })
}

/// The body of `GET $ARB/environments/<n>/<v>/<stage>`.
pub fn environments_json(plan: &Plan) -> Value {
    json!({
        "repository_groups": plan.groups.iter().map(|g| json!({
            "package_type": g.package_type,
            "repository_keys": g.repository_keys,
        })).collect::<Vec<_>>(),
        "is_missing_target_repositories": plan.missing_targets,
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn stage(name: &str, category: &'static str) -> LifecycleStage {
        LifecycleStage {
            name: name.into(),
            scope: "global",
            category,
        }
    }

    fn lifecycle() -> Vec<LifecycleStage> {
        vec![stage("DEV", "promote"), stage("PROD", "release")]
    }

    fn repo(key: &str, t: &str) -> StageRepo {
        StageRepo {
            key: key.into(),
            package_type: t.into(),
        }
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn run(
        stage: &str,
        repos: &[StageRepo],
        inc: &[&str],
        exc: &[&str],
        types: &[&str],
    ) -> Result<Plan, PlanError> {
        let lc = lifecycle();
        let (inc, exc, types) = (s(inc), s(exc), s(types));
        plan(PlanInput {
            stage,
            lifecycle: &lc,
            stage_repos: repos,
            included: &inc,
            excluded: &exc,
            package_types: &types,
        })
    }

    #[test]
    fn unknown_or_foreign_stage_is_refused() {
        let e = run("QA", &[], &[], &[], &["generic"]).unwrap_err();
        assert_eq!(e, PlanError::StageNotInLifecycle("QA".into()));
        assert!(e.message().contains("'QA'"));
    }

    #[test]
    fn stage_name_matches_ignoring_case() {
        let p = run("prod", &[repo("p", "generic")], &[], &[], &["generic"]).unwrap();
        assert_eq!(p.stage, "PROD");
        assert_eq!(p.included, s(&["p"]));
        assert!(!p.missing_targets);
        assert!(p.release);
        let dev = run("dev", &[repo("d", "generic")], &[], &[], &["generic"]).unwrap();
        assert!(!dev.release);
    }

    #[test]
    fn included_repository_must_be_in_the_stage() {
        let e = run("PROD", &[repo("p", "generic")], &["x"], &[], &["generic"]).unwrap_err();
        assert_eq!(
            e,
            PlanError::RepositoryNotInStage {
                repository: "x".into(),
                stage: "PROD".into()
            }
        );
        assert!(e.message().contains("'x'"));
    }

    #[test]
    fn included_keys_select_and_excluded_keys_remove() {
        let repos = [repo("a", "generic"), repo("b", "generic"), repo("c", "npm")];
        let p = run("DEV", &repos, &["b"], &[], &["generic"]).unwrap();
        assert_eq!(p.included, s(&["b"]));
        let p = run("DEV", &repos, &[], &["b"], &["generic", "generic"]).unwrap();
        assert_eq!(p.included, s(&["a"]));
        assert_eq!(p.excluded, s(&["b"]));
        assert_eq!(p.groups.len(), 1);
    }

    #[test]
    fn package_types_without_a_repository_are_missing() {
        let repos = [repo("a", "generic")];
        let p = run("DEV", &repos, &[], &[], &["generic", "opkg"]).unwrap();
        assert!(p.missing_targets);
        let v = environments_json(&p);
        assert_eq!(v["is_missing_target_repositories"], true);
        assert_eq!(v["repository_groups"][0]["repository_keys"][0], "a");
        assert_eq!(v["repository_groups"][1]["package_type"], "opkg");
        assert_eq!(
            v["repository_groups"][1]["repository_keys"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        // a repository of another type receives nothing
        assert_eq!(p.included, s(&["a"]));
    }

    #[test]
    fn lifecycle_stage_lookup() {
        let lc = lifecycle();
        assert_eq!(lifecycle_stage(&lc, "dev"), Some("DEV"));
        assert_eq!(lifecycle_stage(&lc, "nope"), None);
    }
}
