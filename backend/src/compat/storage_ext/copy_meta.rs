//! Copy and move keep the source's metadata (plan 3.13, REQ-AF-STORAGE-019).
//!
//! The copy API (`content/copy.rs`) writes every file with an internal PUT,
//! so the native upload stamps the target with the copy time and the caller.
//! The original keeps the source's `created` and `createdBy` instead; once
//! the files are written, [`carry_over`] sets the target rows' native
//! `created_at`, `updated_at` and `uploaded_by` from their source rows.

use uuid::Uuid;

use crate::api::SharedState;

/// The `(source, target)` path pairs of the copied `files`, mapped with
/// `map` (the copy's path mapping), skipping a file that maps onto itself.
pub fn pairs(files: &[String], map: impl Fn(&str) -> String) -> (Vec<String>, Vec<String>) {
    files
        .iter()
        .filter_map(|f| {
            let t = map(f);
            (t != *f).then(|| (f.clone(), t))
        })
        .unzip()
}

/// Give each copied target file of `to` the timestamps and uploader of its
/// source file in `from`. `sources[i]` was copied to `targets[i]`.
pub async fn carry_over(
    state: &SharedState,
    from: Uuid,
    to: Uuid,
    sources: &[String],
    targets: &[String],
) -> Result<u64, arsenal_store::Error> {
    if sources.is_empty() {
        return Ok(0);
    }
    arsenal_store::query(
        "UPDATE artifacts d SET created_at = s.created_at, updated_at = s.updated_at, \
                uploaded_by = s.uploaded_by \
         FROM unnest($3::text[], $4::text[]) AS m(src, dst) \
         JOIN artifacts s ON s.repository_id = $1 AND s.path = m.src AND s.is_deleted = false \
         WHERE d.repository_id = $2 AND d.path = m.dst AND d.is_deleted = false",
    )
    .bind(from)
    .bind(to)
    .bind(sources)
    .bind(targets)
    .execute(&state.db)
    .await
    .map(|r| r.rows_affected())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_follow_the_mapping_and_skip_identity() {
        let files = vec!["w/a.txt".to_string(), "w/sub/b.txt".to_string()];
        let (s, t) = pairs(&files, |p| p.replacen("w", "tree", 1));
        assert_eq!(s, files);
        assert_eq!(t, vec!["tree/a.txt", "tree/sub/b.txt"]);

        let (s, t) = pairs(&files, |p| p.to_string());
        assert!(s.is_empty() && t.is_empty());

        let (s, _) = pairs(&[], |p| p.to_string());
        assert!(s.is_empty());
    }
}
