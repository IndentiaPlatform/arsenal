//! Summaries belong to immutable pages. An edit invalidates just its own page,
//! including on replay, rollback, attribution and retention deletes.
use super::*;
use chrono::NaiveDate;

#[derive(Default)]
pub(in crate::engine) struct Downloads {
    oldest: Option<DateTime<Utc>>,
    days: BTreeMap<NaiveDate, i64>,
    latest: HashMap<Uuid, DateTime<Utc>>,
}

impl super::super::rows::Page {
    fn downloads(&self, table: &str) -> Result<&Downloads> {
        self.downloads
            .get_or_init(|| {
                let mut out = Downloads::default();
                for row in self.data.values() {
                    let at: DateTime<Utc> = field(table, row, "downloaded_at")?;
                    out.oldest = Some(out.oldest.map_or(at, |old| old.min(at)));
                    *out.days.entry(at.date_naive()).or_default() += 1;
                    if table == "download_statistics" {
                        let id = field(table, row, "artifact_id")?;
                        let last = out.latest.entry(id).or_insert(at);
                        *last = (*last).max(at);
                    }
                }
                Ok(out)
            })
            .as_ref()
            .map_err(invalid)
    }
}

impl StorePool {
    /// Oldest eligible ids and the number of row visits, including cold pages.
    /// The caller rechecks the cutoff on delete since this snapshot can age.
    pub async fn expired_downloads(
        &self,
        proxy: bool,
        cutoff: DateTime<Utc>,
        limit: usize,
    ) -> Result<(Vec<Uuid>, usize)> {
        let table = if proxy {
            "proxy_download_statistics"
        } else {
            "download_statistics"
        };
        let rows = self.snapshot().await?.db.state.tables[table].clone();
        tokio::task::spawn_blocking(move || {
            let mut examined = 0;
            let mut pages = Vec::new();
            for page in rows.pages.values() {
                if page.downloads.get().is_none() {
                    examined += page.data.len();
                }
                if let Some(at) = page.downloads(table)?.oldest
                    && at < cutoff
                {
                    pages.push((at, page));
                }
            }
            pages.sort_unstable_by_key(|(at, _)| *at);
            let mut batch = BinaryHeap::<(DateTime<Utc>, Uuid)>::new();
            for (oldest, page) in pages {
                if batch.len() == limit && batch.peek().is_none_or(|(at, _)| *at < oldest) {
                    break;
                }
                for row in page.data.values() {
                    examined += 1;
                    let at: DateTime<Utc> = field(table, row, "downloaded_at")?;
                    if at < cutoff {
                        batch.push((at, field(table, row, "id")?));
                        if batch.len() > limit {
                            batch.pop();
                        }
                    }
                }
            }
            Ok((
                batch
                    .into_sorted_vec()
                    .into_iter()
                    .map(|(_, id)| id)
                    .collect(),
                examined,
            ))
        })
        .await
        .map_err(|_| crate::Error::WorkerCrashed)?
    }

    /// Daily hosted and proxy counts, inclusive, in UTC.
    pub async fn download_days(
        &self,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<BTreeMap<NaiveDate, (i64, i64)>> {
        if from > to {
            return Ok(BTreeMap::new());
        }
        let view = self.snapshot().await?;
        let hosted = view.db.state.tables["download_statistics"].clone();
        let proxy = view.db.state.tables["proxy_download_statistics"].clone();
        drop(view);
        tokio::task::spawn_blocking(move || {
            let mut days = BTreeMap::new();
            for (table, rows) in [
                ("download_statistics", hosted),
                ("proxy_download_statistics", proxy),
            ] {
                for page in rows.pages.values() {
                    for (&day, &count) in page.downloads(table)?.days.range(from..=to) {
                        let entry = days.entry(day).or_insert((0, 0));
                        if table == "download_statistics" {
                            entry.0 += count;
                        } else {
                            entry.1 += count;
                        }
                    }
                }
            }
            Ok(days)
        })
        .await
        .map_err(|_| crate::Error::WorkerCrashed)?
    }

    /// Keep only the newest retained pull of each requested hosted artifact.
    pub async fn last_downloads(&self, ids: HashSet<Uuid>) -> Result<HashMap<Uuid, DateTime<Utc>>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = self.snapshot().await?.db.state.tables["download_statistics"].clone();
        tokio::task::spawn_blocking(move || {
            let mut latest = HashMap::new();
            for page in rows.pages.values() {
                let pulls = &page.downloads("download_statistics")?.latest;
                for (&id, &at) in pulls {
                    if ids.contains(&id) {
                        let last = latest.entry(id).or_insert(at);
                        *last = (*last).max(at);
                    }
                }
            }
            Ok(latest)
        })
        .await
        .map_err(|_| crate::Error::WorkerCrashed)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Encode, Row, view::View};

    #[test]
    fn download_summaries_follow_snapshots_and_forget_removed_pulls() {
        let mut v = View::new().unwrap();
        let repo: Uuid = v.run("INSERT INTO repositories (name,key,repo_type,format,storage_path) VALUES ('A','a','local','generic','a') RETURNING id", vec![]).unwrap().rows[0].get(0);
        let id: Uuid = v.run("INSERT INTO artifacts (repository_id,path,name,size_bytes,checksum_sha256,storage_key,content_type) VALUES($1,'tool','tool',1,repeat('a',64),'key','application/octet-stream') RETURNING id",vec![repo.encode()]).unwrap().rows[0].get(0);
        let table = "download_statistics";
        let earlier = "2026-03-01T04:30:00Z";
        let later = "2026-03-08T13:00:00Z";
        v.run("INSERT INTO download_statistics (artifact_id,downloaded_at) VALUES($1,$2),($1,$2),($1,$3)",vec![id.encode(), earlier.encode(),later.encode()]).unwrap();
        let old = v.db.state.tables[table].clone();
        let summary = old.pages[&0].downloads(table).unwrap();
        assert_eq!(summary.latest[&id], later.parse::<DateTime<Utc>>().unwrap());
        assert_eq!(summary.days.values().copied().collect::<Vec<_>>(), [2, 1]);
        v.db.begin();
        v.run(
            "DELETE FROM download_statistics WHERE downloaded_at=$1",
            vec![later.encode()],
        )
        .unwrap();
        let page = &v.db.state.tables[table].pages[&0];
        let current = page.downloads(table).unwrap();
        assert_eq!(current.days.len(), 1);
        assert_eq!(
            current.latest[&id],
            earlier.parse::<DateTime<Utc>>().unwrap()
        );
        assert_eq!(summary.days.len(), 2);
        v.db.rollback();
        assert!(std::sync::Arc::ptr_eq(&old, &v.db.state.tables[table]));
        for (sql, expected) in [
            ("SELECT COUNT(*) AS n FROM download_statistics", 3),
            (
                "SELECT COUNT(*) AS n FROM download_statistics WHERE user_id IS NOT NULL",
                0,
            ),
            ("SELECT COUNT(user_id) AS n FROM download_statistics", 0),
            (
                "WITH download_statistics AS (SELECT 1) SELECT COUNT(*) AS n FROM download_statistics",
                1,
            ),
        ] {
            assert_eq!(
                v.run(sql, vec![]).unwrap().rows[0].get::<i64, _>("n"),
                expected
            );
        }
    }
}
