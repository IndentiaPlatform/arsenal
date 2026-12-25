//! Adapt existing local scan results. A report for an older version of the
//! tag or an incomplete inventory must never turn into a clean verdict.
use super::*;
use crate::{
    api::handlers::security,
    services::scan_result_service::{FindingListFilter, ScanResultService},
};
const MIME: &str = "application/vnd.security.vulnerability.report; version=1.1";

#[derive(arsenal_store::FromRow)]
struct Scan {
    id: Uuid,
    checksum_sha256: String,
    status: String,
    scan_completeness: String,
    findings_count: i64,
    critical_count: i64,
    high_count: i64,
    medium_count: i64,
    low_count: i64,
    info_count: i64,
    scanner_version: Option<String>,
    started_at: Option<DateTime<Utc>>,
    completed_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}
impl Scan {
    fn success(&self) -> bool {
        self.status == "completed" && self.scan_completeness == "complete"
    }
    fn severity(&self) -> &'static str {
        if !self.success() {
            "Unknown"
        } else if self.critical_count > 0 {
            "Critical"
        } else if self.high_count > 0 {
            "High"
        } else if self.medium_count > 0 {
            "Medium"
        } else if self.low_count > 0 {
            "Low"
        } else if self.info_count > 0 {
            "Negligible"
        } else if self.findings_count == 0 {
            "None"
        } else {
            "Unknown"
        }
    }
    fn overview(&self) -> Value {
        let status = match self.status.as_str() {
            "pending" => "Pending",
            "running" => "Running",
            _ if self.success() => "Success",
            _ => "Error",
        };
        let mut report = json!({"report_id":self.id,"scan_status":status,"severity":self.severity(),
            "start_time":self.started_at,"end_time":self.completed_at,"scanner":{"name":"Arsenal","version":self.scanner_version}});
        if self.success() {
            report["summary"] = json!({"total":self.findings_count,"summary":{"Critical":self.critical_count,
                "High":self.high_count,"Medium":self.medium_count,"Low":self.low_count,"Negligible":self.info_count}});
        }
        json!({(MIME):report})
    }
}

async fn latest(
    state: &SharedState,
    repo: &Repository,
    rows: &[Artifact],
) -> Result<BTreeMap<String, Scan>> {
    let mut scans = BTreeMap::<String, Scan>::new();
    let ids = rows
        .iter()
        .flat_map(|a| a.tags.iter().filter_map(|t| t.row_id))
        .collect::<Vec<_>>();
    for page in ids.chunks(500) {
        let page: Vec<Scan> = arsenal_store::query_as(
            "SELECT s.id,s.checksum_sha256,s.status,s.scan_completeness,s.findings_count, \
             s.critical_count,s.high_count,s.medium_count,s.low_count,s.info_count,s.scanner_version, \
             s.started_at,s.completed_at,s.created_at FROM scan_results s \
             JOIN artifacts a ON a.id=s.artifact_id AND a.repository_id=s.repository_id AND a.checksum_sha256=s.checksum_sha256 \
             WHERE s.repository_id=$1 AND s.artifact_id=ANY($2) AND a.is_deleted=false \
             AND s.scan_type='image' AND s.origin='local_scan'"
        )
        .bind(repo.id)
        .bind(page.to_vec())
        .fetch_all(&state.db)
        .await?;
        for scan in page {
            let digest = format!("sha256:{}", scan.checksum_sha256);
            if scans
                .get(&digest)
                .is_none_or(|s| (scan.created_at, scan.id) > (s.created_at, s.id))
            {
                scans.insert(digest, scan);
            }
        }
    }
    Ok(scans)
}

pub(super) async fn overviews(
    state: &SharedState,
    repo: &Repository,
    rows: &[Artifact],
) -> Result<BTreeMap<String, Value>> {
    Ok(latest(state, repo, rows)
        .await?
        .into_iter()
        .map(|(key, s)| (key, s.overview()))
        .collect())
}

pub(in crate::compat::harbor) async fn report(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(path): Path<Named>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    if headers.get("x-accept-vulnerabilities").is_some_and(|h| {
        !h.to_str()
            .unwrap_or_default()
            .split(',')
            .any(|v| v.trim() == MIME)
    }) {
        return Err(Error(
            Status::NOT_ACCEPTABLE,
            "Unsupported report media type",
        ));
    }
    let (repo, _, a) = resolve(&state, &user, path).await?;
    let scan = latest(&state, &repo, std::slice::from_ref(&a))
        .await?
        .remove(&a.digest)
        .ok_or(MISSING)?;
    if !scan.success() {
        return Err(Error(Status::PRECONDITION_FAILED, "No complete report"));
    }
    let svc = ScanResultService::new(state.db.clone());
    let mut findings = vec![];
    loop {
        let (page, total) = svc
            .list_findings(
                scan.id,
                &FindingListFilter::default(),
                findings.len() as i64,
                500,
            )
            .await?;
        if page.is_empty() && (findings.len() as i64) < total {
            return Err(Error(
                Status::SERVICE_UNAVAILABLE,
                "Report changed during retrieval",
            ));
        }
        for finding in page {
            let severity = match finding.severity.as_str() {
                "critical" => "Critical",
                "high" => "High",
                "medium" => "Medium",
                "low" => "Low",
                "info" => "Negligible",
                _ => "Unknown",
            };
            findings.push(json!({"id":finding.cve_id.unwrap_or(finding.title),"package":finding.affected_component,
                "version":finding.affected_version,"fix_version":finding.fixed_version,"severity":severity,
                "description":finding.description,"links":finding.source_url.into_iter().collect::<Vec<_>>() }));
        }
        if findings.len() as i64 >= total {
            break;
        }
    }
    if findings.len() as i64 != scan.findings_count {
        return Err(Error(
            Status::SERVICE_UNAVAILABLE,
            "Incomplete finding list",
        ));
    }
    Ok(Json(
        json!({(MIME):{"generated_at":scan.completed_at,"artifact":{"digest":a.digest,"mime_type":a.media_type},
        "scanner":{"name":"Arsenal","version":scan.scanner_version},"severity":scan.severity(),"vulnerabilities":findings}}),
    ))
}

pub(in crate::compat::harbor) async fn trigger(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(path): Path<Named>,
) -> Result<Status> {
    user.require_unscoped_admin("Harbor scans")?;
    let (_, _, a) = resolve(&state, &user, path).await?;
    let row = a.tags.iter().find_map(|t| t.row_id).ok_or(MISSING)?;
    let req = Request::builder()
        .method(Method::POST)
        .uri("/scan")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"artifact_id":row}).to_string()))
        .map_err(|_| INVALID)?;
    let response = security::router()
        .layer(Extension(user))
        .with_state(state)
        .oneshot(req)
        .await
        .expect("infallible security router");
    if !response.status().is_success() {
        return Err(Error(response.status(), "Scan submission failed"));
    }
    Ok(Status::ACCEPTED)
}
