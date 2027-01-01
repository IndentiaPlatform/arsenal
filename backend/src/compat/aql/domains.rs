//! The head of an AQL query: `<domain>.<action>(` (PLAN-core 4.1.1,
//! REQ-AF-SEARCH-011, 012, 018; REQ-AF-BUILDS-015, 027).
//!
//! Every primary domain of the original parses here. The `items` domain is
//! evaluated by [`super::eval`]; the others answer from their own loaders
//! (PLAN-core 4.1.5). A singular `build.find`, an unknown domain or an action
//! a domain does not offer is a parse error, as on the original.

/// A primary AQL domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Domain {
    #[default]
    Items,
    Builds,
    BuildPromotions,
    BuildProperties,
    Modules,
    ModuleProperties,
    Artifacts,
    Dependencies,
    Stats,
    Properties,
    ItemInfos,
    Releases,
    ReleaseArtifacts,
}

impl Domain {
    /// The domain named before `.find` (exact, lower case).
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "items" => Self::Items,
            "builds" => Self::Builds,
            "build.promotions" => Self::BuildPromotions,
            "build.properties" => Self::BuildProperties,
            "modules" => Self::Modules,
            "module.properties" => Self::ModuleProperties,
            "artifacts" => Self::Artifacts,
            "dependencies" => Self::Dependencies,
            "stats" => Self::Stats,
            "properties" => Self::Properties,
            "item.infos" => Self::ItemInfos,
            "releases" => Self::Releases,
            "release_artifacts" => Self::ReleaseArtifacts,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Items => "items",
            Self::Builds => "builds",
            Self::BuildPromotions => "build.promotions",
            Self::BuildProperties => "build.properties",
            Self::Modules => "modules",
            Self::ModuleProperties => "module.properties",
            Self::Artifacts => "artifacts",
            Self::Dependencies => "dependencies",
            Self::Stats => "stats",
            Self::Properties => "properties",
            Self::ItemInfos => "item.infos",
            Self::Releases => "releases",
            Self::ReleaseArtifacts => "release_artifacts",
        }
    }
}

/// What the query does with the matches.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Action {
    #[default]
    Find,
    /// `items.delete(...)`: over REST it only returns the matches
    /// (REQ-AF-SEARCH-018).
    Delete,
    /// `properties.update(...).keys(...).newValue(v)` (REQ-AF-BUILDS-027).
    Update {
        keys: Vec<String>,
        new_value: String,
    },
}

/// The parsed head: the domain, the action (an `Update` still without keys
/// and value, which the tail methods add) and the text from the `(` of the
/// main call on.
#[derive(Debug, PartialEq, Eq)]
pub struct Head<'a> {
    pub domain: Domain,
    pub action: Action,
    pub rest: &'a str,
}

fn parse_error(msg: impl Into<String>) -> String {
    format!("Failed to parse query: {}", msg.into())
}

/// Split `<domain>.<action>(...)` into its parts.
pub fn parse_head(text: &str) -> Result<Head<'_>, String> {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_'))
        .unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    let Some((domain, action)) = name.rsplit_once('.') else {
        return Err(parse_error(format!(
            "expected <domain>.find(...), got '{name}'"
        )));
    };
    let domain =
        Domain::parse(domain).ok_or_else(|| parse_error(format!("unknown domain '{domain}'")))?;
    let action = match (domain, action) {
        (_, "find") => Action::Find,
        (Domain::Items, "delete") => Action::Delete,
        (Domain::Properties, "update") => Action::Update {
            keys: Vec::new(),
            new_value: String::new(),
        },
        (d, a) => {
            return Err(parse_error(format!(
                "syntax error near the following sub-query: the {} domain has no action '{a}'",
                d.name()
            )))
        }
    };
    if !rest.trim_start().starts_with('(') {
        return Err(parse_error("expected '('"));
    }
    Ok(Head {
        domain,
        action,
        rest,
    })
}

/// The quoted names of `.keys("k1","k2")`.
pub fn keys_of(arg: &str) -> Result<Vec<String>, String> {
    let keys: Vec<String> =
        serde_json::from_str(&format!("[{arg}]")).map_err(|e| parse_error(e.to_string()))?;
    if keys.is_empty() || keys.iter().any(|k| k.is_empty()) {
        return Err(parse_error("keys(...) needs at least one property key"));
    }
    Ok(keys)
}

/// The quoted value of `.newValue("v")`.
pub fn new_value_of(arg: &str) -> Result<String, String> {
    serde_json::from_str::<String>(arg.trim()).map_err(|e| parse_error(e.to_string()))
}

/// An `Update` is complete only with keys and a value: without
/// `.newValue(...)` the original refuses it as a parse error.
pub fn check_complete(action: &Action, saw_keys: bool, saw_value: bool) -> Result<(), String> {
    match action {
        Action::Update { .. } if !saw_keys => Err(parse_error(
            "syntax error near the following sub-query: update needs .keys(...)",
        )),
        Action::Update { .. } if !saw_value => Err(parse_error(
            "syntax error near the following sub-query: update needs .newValue(...)",
        )),
        _ => Ok(()),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Domain; 13] = [
        Domain::Items,
        Domain::Builds,
        Domain::BuildPromotions,
        Domain::BuildProperties,
        Domain::Modules,
        Domain::ModuleProperties,
        Domain::Artifacts,
        Domain::Dependencies,
        Domain::Stats,
        Domain::Properties,
        Domain::ItemInfos,
        Domain::Releases,
        Domain::ReleaseArtifacts,
    ];

    #[test]
    fn every_domain_round_trips_its_name() {
        for d in ALL {
            assert_eq!(Domain::parse(d.name()), Some(d));
            let text = format!("{}.find({{}})", d.name());
            let h = parse_head(&text).unwrap();
            assert_eq!((h.domain, h.action), (d, Action::Find));
            assert_eq!(h.rest, "({})");
        }
    }

    #[test]
    fn singular_unknown_and_upper_case_domains_are_parse_errors() {
        for q in [
            "build.find({})",
            "foo.find({})",
            "Items.find({})",
            "find({})",
            "items",
        ] {
            let e = parse_head(q).unwrap_err();
            assert!(e.starts_with("Failed to parse query"), "{q}: {e}");
        }
    }

    #[test]
    fn actions_belong_to_their_domain() {
        assert_eq!(
            parse_head("items.delete({})").unwrap().action,
            Action::Delete
        );
        assert!(matches!(
            parse_head("properties.update({})").unwrap().action,
            Action::Update { .. }
        ));
        assert!(parse_head("builds.delete({})").is_err());
        assert!(parse_head("items.update({})").is_err());
        assert!(parse_head("items.find").is_err());
    }

    #[test]
    fn update_needs_keys_and_a_new_value() {
        assert_eq!(keys_of(r#""k1", "k2""#).unwrap(), vec!["k1", "k2"]);
        assert!(keys_of("").is_err());
        assert!(keys_of(r#""""#).is_err());
        assert_eq!(new_value_of(r#" "nv" "#).unwrap(), "nv");
        assert!(new_value_of("nv").is_err());
        let u = Action::Update {
            keys: vec![],
            new_value: String::new(),
        };
        assert!(check_complete(&u, true, true).is_ok());
        assert!(check_complete(&u, true, false)
            .unwrap_err()
            .contains("newValue"));
        assert!(check_complete(&u, false, true).is_err());
        assert!(check_complete(&Action::Find, false, false).is_ok());
        // REQ-LATER-MISC-034: worded as the original's parse error.
        assert!(check_complete(&u, false, true)
            .unwrap_err()
            .contains("syntax error near the following sub-query"));
        assert!(parse_head(r#"build.properties.update({"build.name":"x"})"#)
            .err()
            .unwrap()
            .contains("syntax error near the following sub-query"));
    }
}
