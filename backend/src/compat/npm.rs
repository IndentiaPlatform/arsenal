//! npm repository layout in the Artifactory URL space.
//!
//! Artifactory stores an npm tarball at `<name>/-/<name>-<ver>.tgz`, and a
//! scoped one at `@s/n/-/@s/n-<ver>.tgz` (the scope repeated in the file
//! segment). The fork stores publishes at `<name>/<ver>/<file>` and serves
//! the npm client URL `@s/n/-/n-<ver>.tgz`. These pure helpers translate
//! between the three shapes so the content and storage APIs answer on the
//! Artifactory paths, and derive the `npm.name`/`npm.version` properties
//! Artifactory sets on every npm tarball (REQ-NPM-003, REQ-NPM-021).

use std::collections::BTreeMap;

use crate::formats::npm::{normalize_lookup_path, tarball_url_path_from_stored};

/// Whether a `repository_format` key serves the npm wire format.
pub fn is_npm(format: &str) -> bool {
    crate::api::handlers::npm::is_npm_family_format_key(format)
}

/// The npm client path of an Artifactory path: the scoped
/// `@s/n/-/@s/n-1.0.0.tgz` becomes `@s/n/-/n-1.0.0.tgz`. Anything else is
/// returned unchanged.
pub fn client_path(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        [scope, name, "-", scope2, file]
            if scope.starts_with('@')
                && scope == scope2
                && file.starts_with(&format!("{name}-")) =>
        {
            format!("{scope}/{name}/-/{file}")
        }
        _ => path.to_string(),
    }
}

/// The Artifactory path of an npm client path (inverse of [`client_path`]):
/// `@s/n/-/n-1.0.0.tgz` becomes `@s/n/-/@s/n-1.0.0.tgz`.
pub fn artifactory_path(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        [scope, name, "-", file]
            if scope.starts_with('@') && file.starts_with(&format!("{name}-")) =>
        {
            format!("{scope}/{name}/-/{scope}/{file}")
        }
        _ => path.to_string(),
    }
}

/// The Artifactory path of a stored artifact path (`<name>/<ver>/<file>`).
/// Paths that are not a stored tarball are returned unchanged.
pub fn artifactory_from_stored(stored: &str) -> String {
    match tarball_url_path_from_stored(stored) {
        Some(url) => artifactory_path(&url),
        None => stored.to_string(),
    }
}

/// The stored paths an Artifactory path may name, most literal first
/// (duplicates removed).
pub fn stored_candidates(path: &str) -> Vec<String> {
    let client = client_path(path);
    let mut out = vec![path.to_string()];
    for c in [Some(client.clone()), normalize_lookup_path(&client)]
        .into_iter()
        .flatten()
    {
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// `(name, version)` of an npm tarball path in any of the three shapes.
pub fn tarball_coords(path: &str) -> Option<(String, String)> {
    let client = client_path(path);
    let client = tarball_url_path_from_stored(&client).unwrap_or(client);
    let parts: Vec<&str> = client.split('/').collect();
    let (name, short, file) = match parts.as_slice() {
        [scope, short, "-", file] if scope.starts_with('@') => {
            (format!("{scope}/{short}"), *short, *file)
        }
        [name, "-", file] if !name.starts_with('@') => (name.to_string(), *name, *file),
        _ => return None,
    };
    let version = file
        .strip_prefix(&format!("{short}-"))?
        .strip_suffix(".tgz")?;
    (!version.is_empty()).then(|| (name, version.to_string()))
}

/// Add the derived `npm.name`/`npm.version` properties of a tarball path to
/// `props`, unless the item already carries an explicit value for the key.
pub fn add_derived_properties(path: &str, props: &mut BTreeMap<String, Vec<String>>) {
    if let Some((name, version)) = tarball_coords(path) {
        props.entry("npm.name".into()).or_insert_with(|| vec![name]);
        props
            .entry("npm.version".into())
            .or_insert_with(|| vec![version]);
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_paths_translate_both_ways() {
        let af = "@s/pathy/-/@s/pathy-1.0.0.tgz";
        let client = "@s/pathy/-/pathy-1.0.0.tgz";
        assert_eq!(client_path(af), client);
        assert_eq!(artifactory_path(client), af);
        assert_eq!(
            artifactory_from_stored("@s/pathy/1.0.0/pathy-1.0.0.tgz"),
            af
        );
        // Unscoped and non-tarball paths are left alone.
        for p in ["a/-/a-1.0.0.tgz", "a/package.json", "@s/x/-/@t/x-1.tgz"] {
            assert_eq!(client_path(p), p);
        }
        assert_eq!(artifactory_path("a/-/a-1.0.0.tgz"), "a/-/a-1.0.0.tgz");
        assert_eq!(
            artifactory_from_stored("a/1.0.0/a-1.0.0.tgz"),
            "a/-/a-1.0.0.tgz"
        );
        assert_eq!(artifactory_from_stored("raw/file.bin"), "raw/file.bin");
    }

    #[test]
    fn candidates_cover_the_stored_layout() {
        assert_eq!(
            stored_candidates("a/-/a-1.0.0.tgz"),
            vec!["a/-/a-1.0.0.tgz", "a/1.0.0/a-1.0.0.tgz"]
        );
        assert_eq!(
            stored_candidates("@s/p/-/@s/p-2.0.0.tgz"),
            vec![
                "@s/p/-/@s/p-2.0.0.tgz",
                "@s/p/-/p-2.0.0.tgz",
                "@s/p/2.0.0/p-2.0.0.tgz"
            ]
        );
        assert_eq!(stored_candidates("x/y.txt"), vec!["x/y.txt"]);
    }

    #[test]
    fn coords_and_derived_properties() {
        let want = |n: &str, v: &str| Some((n.to_string(), v.to_string()));
        assert_eq!(
            tarball_coords("is-number/-/is-number-7.0.0.tgz"),
            want("is-number", "7.0.0")
        );
        assert_eq!(
            tarball_coords("@s/p/-/@s/p-1.0.0-rc.1.tgz"),
            want("@s/p", "1.0.0-rc.1")
        );
        assert_eq!(tarball_coords("@s/p/-/p-1.0.0.tgz"), want("@s/p", "1.0.0"));
        assert_eq!(tarball_coords("p/4.5.6/p-4.5.6.tgz"), want("p", "4.5.6"));
        assert_eq!(tarball_coords("p/-/q-1.0.0.tgz"), None);
        assert_eq!(tarball_coords("p/-/p-.tgz"), None);
        assert_eq!(tarball_coords("p/package.json"), None);

        let mut props = BTreeMap::new();
        props.insert("npm.name".to_string(), vec!["explicit".to_string()]);
        add_derived_properties("p/-/p-1.2.3.tgz", &mut props);
        assert_eq!(props["npm.name"], vec!["explicit"]);
        assert_eq!(props["npm.version"], vec!["1.2.3"]);
        let mut none = BTreeMap::new();
        add_derived_properties("p/readme.md", &mut none);
        assert!(none.is_empty());
    }
}
