//! Opt-in index benchmark. This excludes IndentiaDB synchronization, HTTP,
//! repository discovery, ACL evaluation and package coordinate parsing.
use super::*;
use crate::{Encode, view::View};
use std::{sync::Arc, time::Instant};

#[test]
#[ignore = "allocates a synthetic catalog of one million rows"]
fn overview_index_scale() {
    let mut view = View::new().unwrap();
    let state = &mut view.db.state;
    let fields = &CAT.tables["artifacts"].fields;
    let col = |key: &str| fields.iter().position(|v| v == key).unwrap();
    let mut row = vec![Cell::Null; fields.len()];
    let repo = Uuid::new_v4();
    row[col("repository_id")] = repo.encode();
    row[col("size_bytes")] = 100_i64.encode();
    row[col("is_deleted")] = false.encode();
    let (path, updated, digest) = (col("path"), col("updated_at"), col("checksum_sha256"));
    let mut previous = 0;
    for n in [100_000_i64, 1_000_000] {
        let data = Arc::make_mut(state.tables.get_mut("artifacts").unwrap());
        for i in previous..n {
            row[path] = format!("tool-{}/v{}/file.zip", i % 1000, i / 1000).encode();
            row[updated] = DateTime::<Utc>::from_timestamp(1_700_000_000 + i, 0)
                .unwrap()
                .encode();
            row[digest] = format!("{i:064x}").encode();
            data.insert(i, Arc::new(row.clone()));
        }
        let cold = Instant::now();
        let index = Overview::rebuild(state).unwrap();
        let rebuild = cold.elapsed();
        let mut times = Vec::with_capacity(1000);
        for _ in 0..1000 {
            let since = Instant::now();
            let totals = std::hint::black_box(index.totals.clone());
            assert_eq!(totals.binaries_count, n);
            let mut visits = 0;
            // Distinct names and timestamps for the first fifteen files.
            index
                .visit(state, &[repo], false, &mut |_, _, item| {
                    let Publication::File { path, .. } = item else {
                        panic!()
                    };
                    assert!(path.starts_with("tool-"));
                    visits += 1;
                    visits == 15
                })
                .unwrap();
            assert_eq!(visits, 15);
            times.push(since.elapsed());
        }
        times.sort_unstable();
        println!(
            "rows={n} rebuild={rebuild:?} reads=1000 candidates=15 p50={:?} p95={:?} p99={:?}",
            times[499], times[949], times[989]
        );
        previous = n;
    }
}
