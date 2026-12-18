// IndentiaDB tenant-scoped tokens can access only their sources/{tenant}
// prefix. This is the same namespace as registry/indentiadb.mjs.
pub(super) fn namespace(tenant: &str) -> Option<String> {
    if !tenant.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        || tenant.len() > 63
        || !tenant
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    Some(format!("https://id.indentia.ai/sources/{tenant}/arsenal/"))
}

#[cfg(ak_test_shard = "handlers-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tenant_namespace_matches_token_scope() {
        for slug in [
            "example-1",
            "3rd-party",
            "00000000-0000-4000-a000-000000000000",
        ] {
            assert_eq!(
                namespace(slug).unwrap(),
                format!("https://id.indentia.ai/sources/{slug}/arsenal/")
            );
        }
        for invalid in [
            "",
            "-shop",
            "Shop",
            "a> } #",
            "a/b",
            "a%2fb",
            &"a".repeat(64),
        ] {
            assert!(namespace(invalid).is_none());
        }
    }
}
