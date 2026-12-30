//! The catalogue of every metric the backend records: its kind and the help
//! text `/metrics` renders as `# HELP`.
//!
//! The `metrics` facade registers a series the first time it is touched, so
//! without this module the exposition carried no `# HELP` lines at all and a
//! counter only appeared after its first event: a dashboard showed "No data"
//! and `rate()` missed the first increment. [`describe_all`] gives every
//! metric its description, and [`zero_unlabelled_counters`] registers every
//! counter without labels at 0, both once at startup after the recorder is
//! installed.
//!
//! Labelled counters cannot be pre-registered: their label values (a
//! repository key, a format) are only known when the event happens.
//! Gauges are not zeroed either, because a gauge read as 0 before its first
//! sample would be a wrong value rather than a missing one.
//!
//! A test in this module scans the backend source and fails when a metric is
//! recorded that is not listed here, so a new metric cannot ship without its
//! help text.

use metrics::{counter, describe_counter, describe_gauge, describe_histogram};

/// What kind of instrument a catalogued metric is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Counter,
    Gauge,
    Histogram,
}

/// One catalogued metric.
#[derive(Debug, Clone, Copy)]
pub struct MetricDef {
    pub name: &'static str,
    pub kind: Kind,
    /// Whether the metric carries labels (and so cannot be pre-registered).
    pub labelled: bool,
    pub help: &'static str,
}

const fn c(name: &'static str, labelled: bool, help: &'static str) -> MetricDef {
    MetricDef {
        name,
        kind: Kind::Counter,
        labelled,
        help,
    }
}

const fn g(name: &'static str, labelled: bool, help: &'static str) -> MetricDef {
    MetricDef {
        name,
        kind: Kind::Gauge,
        labelled,
        help,
    }
}

const fn h(name: &'static str, labelled: bool, help: &'static str) -> MetricDef {
    MetricDef {
        name,
        kind: Kind::Histogram,
        labelled,
        help,
    }
}

/// Every metric the backend records, sorted by name.
pub const CATALOG: &[MetricDef] = &[
    c("ak_age_gate_blocked_requests_total", true, "Download requests refused by the age gate because the requested version is too new."),
    c("ak_age_gate_filtered_metadata_total", true, "Metadata listings (npm packument, PyPI simple index) from which the age gate withheld at least one version."),
    g("ak_artifact_bytes", false, "Logical size in bytes of all live (not deleted) artifacts, refreshed by the scheduler."),
    c("ak_artifact_downloads_total", true, "Artifact downloads served, by format and repository."),
    h("ak_artifact_upload_size_bytes", true, "Size of committed artifact uploads in bytes, by format."),
    c("ak_artifact_uploads_total", true, "Artifact uploads committed, by format and repository."),
    g("ak_artifacts", false, "Number of live (not deleted) artifacts, refreshed by the scheduler."),
    g("ak_artifacts_total", false, "Deprecated: use ak_artifacts. Number of live artifacts; a gauge despite the _total suffix."),
    c("ak_audit_stream_failures_total", true, "Structured audit-stream records that could not be delivered, by reason."),
    c("ak_auth_failures_total", true, "Rejected credentials, by surface (api, ui, a package format) and reason."),
    h("ak_backup_duration_seconds", true, "Duration of backup runs in seconds, by backup type."),
    c("ak_backup_operations_total", true, "Backup runs, by type and status (success or failure)."),
    c("ak_cache_invalidation_conservative_flushes_total", false, "Full flushes of the local caches after a listener (re)start or an unparseable invalidation."),
    c("ak_cache_invalidation_events_total", false, "Cache invalidation notifications received from other replicas."),
    c("ak_cache_invalidation_notify_errors_total", false, "Cache invalidation notifications that could not be published to other replicas."),
    c("ak_cache_invalidation_parse_errors_total", false, "Cache invalidation notifications that could not be parsed."),
    c("ak_cache_invalidation_reconnects_total", false, "Reconnects of the cache invalidation listener."),
    c("ak_cleanup_items_removed_total", true, "Items removed by cleanup runs, by item type."),
    c("ak_conda_allowlist_dropped_total", true, "Conda packages dropped from a virtual repository's merged metadata by a member allowlist."),
    c("ak_conda_attestation_total", true, "Conda attestation checks, by outcome and repository."),
    c("ak_conda_install_script_findings_total", true, "Conda packages found to carry install scripts, by kind and repository."),
    g("ak_conda_repodata_regenerations_in_flight", false, "Conda repodata documents being regenerated right now."),
    c("ak_conda_repodata_requests_shed_total", false, "Conda repodata requests answered 503 because the document was not ready in time."),
    g("ak_conda_virtual_merge_bytes_reserved", false, "Bytes of the buffered-metadata budget reserved by running virtual conda merges."),
    c("ak_conda_virtual_merge_cache_hits_total", true, "Virtual conda metadata requests answered from the merge cache, by document kind."),
    c("ak_conda_virtual_merge_cache_misses_total", true, "Virtual conda metadata requests that started a merge, by document kind."),
    g("ak_conda_virtual_merge_inflight", false, "Virtual conda merges running right now."),
    c("ak_conda_virtual_merge_rejected_total", true, "Virtual conda merges shed with 503 for lack of a merge slot or budget, by kind and reason."),
    c("ak_db_pool_connection_failures_total", true, "Database connection failures, by stage (startup or request)."),
    g("ak_db_pool_connections_active", false, "Database pool connections in use."),
    g("ak_db_pool_connections_idle", false, "Database pool connections open and idle."),
    g("ak_db_pool_connections_max", false, "Configured maximum size of the database pool."),
    g("ak_db_pool_connections_size", false, "Database pool connections open (active plus idle)."),
    g("ak_download_event_queue_depth", false, "Download events waiting in the bounded queue to be persisted."),
    c("ak_download_events_dropped_total", true, "Download events dropped before they were persisted, by kind and reason."),
    g("ak_http_connections_open", false, "HTTP connections accepted and not yet closed."),
    c("ak_http_header_read_timeouts_total", false, "HTTP connections closed because the client did not send a complete request head in time."),
    h("ak_http_request_duration_seconds", true, "HTTP request duration in seconds, by method, route template and status."),
    g("ak_http_requests_in_flight", true, "HTTP requests being served right now, by method and route template."),
    c("ak_http_requests_total", true, "HTTP requests received, by method and route template."),
    c("ak_http_responses_total", true, "HTTP responses sent, by method, route template and status code."),
    c("ak_npm_attestation_cache_lookups_total", true, "npm attestation cache lookups, by repository and result."),
    c("ak_oci_blob_scope_misses_total", true, "OCI blob reads under an image that does not hold the blob, by mode (refused or reported)."),
    c("ak_oci_image_scope_links_backfilled_total", false, "OCI manifest-to-image links created by the backfill."),
    c("ak_oci_manifest_reads_without_row_total", false, "OCI manifest reads resolved without an oci_manifests row."),
    c("ak_oci_manifests_reconcile_failures_total", false, "Failed OCI manifest reconcile passes."),
    c("ak_oci_manifests_reconcile_rows_added_total", false, "Missing oci_manifests rows added by the reconcile."),
    c("ak_oci_manifests_reconcile_rows_removed_total", false, "Stale oci_manifests rows removed by the reconcile."),
    c("ak_outbound_url_blocked_total", true, "Outbound URLs refused by policy, by label and reason."),
    g("ak_peer_sync_tasks", true, "Replication tasks waiting for a peer, by peer and status (pending, in_progress, failed; failed counts the ones out of retries)."),
    c("ak_proxy_cache_cap_evicted_bytes_total", true, "Bytes evicted from a proxy cache to stay under its size cap, by repository."),
    c("ak_proxy_cache_cap_evicted_entries_total", true, "Entries evicted from a proxy cache to stay under its size cap, by repository."),
    c("ak_proxy_cache_cap_refusing_total", true, "Proxy cache writes refused because the cache is at its cap, by repository."),
    c("ak_proxy_cache_checksum_mismatch_total", true, "Proxied files whose content did not match the expected checksum, by repository."),
    c("ak_proxy_cache_lookups_total", true, "Proxy cache lookups, by repository and result (hit or miss)."),
    c("ak_proxy_cache_publish_failures_total", true, "Proxy cache entries that could not be written to storage, by backend and error class."),
    c("ak_proxy_cache_quota_exceeded_total", true, "Proxy cache writes refused by the storage quota, by repository."),
    h("ak_proxy_download_batch_size", false, "Number of proxy download events in each batch."),
    c("ak_proxy_kept_on_upstream_not_found_total", true, "Cached proxy entries kept although the upstream now answers not found, by repository."),
    g("ak_proxy_metadata_sub_budget_saturation_ratio", true, "Share of the proxy metadata budget in use, by metadata family."),
    c("ak_proxy_scan_abandoned_total", false, "Queued fail-closed proxy scans dropped because no request waited for them any more."),
    c("ak_proxy_scan_queue_refused_total", true, "Proxied files not scanned for now because the in-flight scan table was full, by limit."),
    c("ak_proxy_scan_unscannable_total", true, "Proxied files that could not be scanned, by format, reason and repository."),
    c("ak_proxy_scan_verdicts_total", true, "Proxy scan verdicts, by verdict and the action taken."),
    c("ak_proxy_stale_if_error_responses_total", true, "Stale proxy cache entries served because the upstream failed, by repository."),
    c("ak_quota_refusals_total", true, "Requests refused by a storage or transfer quota, by kind."),
    c("ak_rate_limit_rejections_total", true, "Requests refused with 429 by a rate limiter, by limiter."),
    g("ak_registry_projection_rows", true, "Number of rows in each registry projection table."),
    c("ak_repo_metadata_cache_requests_total", true, "Repository metadata cache requests, by format and result."),
    h("ak_repo_metadata_regeneration_seconds", true, "Duration of repository metadata regenerations in seconds, by format."),
    c("ak_repo_metadata_regenerations_total", true, "Repository metadata regenerations, by format and scope."),
    g("ak_repositories", false, "Number of repositories, refreshed by the scheduler."),
    g("ak_repositories_total", false, "Deprecated: use ak_repositories. Number of repositories; a gauge despite the _total suffix."),
    h("ak_rpm_repodata_build_seconds", false, "Duration of RPM repodata builds in seconds."),
    c("ak_rpm_repodata_builds_total", true, "RPM repodata builds, by result."),
    c("ak_rpm_repodata_heal_retry_markers_total", false, "RPM packages settled with a retry marker after repeated transient heal failures."),
    c("ak_rpm_repodata_heal_transient_failures_total", false, "Transient failures while healing RPM package metadata."),
    h("ak_scan_job_duration_seconds", true, "Duration of drained scan jobs in seconds, by job kind."),
    c("ak_scan_jobs_total", true, "Scan jobs drained from the queue, by kind and outcome."),
    g("ak_scan_queue_consumers", false, "Workers currently holding a live claim on the scan queue (cluster-wide)."),
    g("ak_scan_queue_depth", true, "Scan jobs in the queue, by kind and state."),
    g("ak_scan_queue_oldest_pending_seconds", true, "Age in seconds of the oldest pending scan job, by kind."),
    h("ak_scan_queue_wait_seconds", true, "Time in seconds a scan job waited before a worker claimed it, by kind."),
    g("ak_scan_worker_slots_capacity", false, "Extraction slots of this scan worker."),
    g("ak_scan_worker_slots_in_flight", false, "Extraction slots of this scan worker in use."),
    c("ak_scanner_health_check_failures_total", true, "Failed scanner health checks, by scanner and reason."),
    h("ak_security_scan_duration_seconds", true, "Duration of security scans in seconds, by scanner."),
    c("ak_security_scans_total", true, "Security scans run, by scanner and status (success or failure)."),
    g("ak_serve_verify_buffer_bytes_reserved", false, "Bytes of the serve-time verification buffer budget in use."),
    c("ak_serve_verify_buffer_fallback_total", false, "Small objects verified while streaming because the verification buffer budget was full."),
    c("ak_ssrf_blocks_total", true, "Outbound URLs refused by the SSRF guard, by surface."),
    g("ak_storage_backends_skipped", false, "Configured storage backends skipped at startup because they could not be opened."),
    c("ak_storage_gc_budget_stops_total", true, "Storage GC passes stopped early by a budget, by budget."),
    c("ak_storage_gc_bytes_freed_total", true, "Bytes freed by storage garbage collection, by sweep."),
    c("ak_storage_gc_delete_failures_total", true, "Storage GC deletes that failed and will be retried, by sweep."),
    c("ak_storage_gc_deletes_skipped_live_total", true, "Storage GC deletes skipped because the object was referenced again, by sweep."),
    g("ak_storage_gc_journal_oldest_age_seconds", false, "Age in seconds of the oldest entry waiting in the storage GC journal."),
    g("ak_storage_gc_journal_rows", false, "Entries waiting in the storage GC journal."),
    c("ak_storage_gc_objects_deleted_total", true, "Objects deleted by storage garbage collection, by sweep."),
    g("ak_storage_quota_bytes", false, "Configured instance storage quota in bytes (0 when no quota is set)."),
    g("ak_storage_used_bytes", false, "Storage used in bytes: the usage ledger (hosted, proxy and OCI) when a storage quota is set, otherwise the size of live artifacts."),
    g("ak_transfer_quota_bytes", false, "Configured transfer quota per period in bytes (0 when no quota is set)."),
    g("ak_transfer_used_bytes", false, "Bytes transferred in the current quota period."),
    g("ak_users", false, "Number of user accounts, refreshed by the scheduler."),
    g("ak_users_total", false, "Deprecated: use ak_users. Number of user accounts; a gauge despite the _total suffix."),
    c("ak_virtual_member_download_timeouts_total", true, "Downloads from a virtual repository member that timed out, by member."),
    c("ak_virtual_member_metadata_failures_total", true, "Metadata fetches from a virtual repository member that failed, by format, member and reason."),
    c("ak_virtual_member_metadata_timeouts_total", true, "Metadata fetches from a virtual repository member that timed out, by member."),
    c("ak_webhook_dead_letter_total", true, "Webhook deliveries given up after their retries, by event."),
    c("ak_webhook_deliveries_enqueue_failed_total", true, "Webhook deliveries that could not be queued, by event and reason."),
    c("ak_webhook_deliveries_enqueued_total", true, "Webhook deliveries queued, by event."),
    c("ak_webhook_deliveries_total", true, "Webhook delivery attempts, by event and status."),
    c("email_dispatch_attempted_total", true, "Notification emails attempted, by event type."),
    c("email_dispatch_rate_limited_total", true, "Notification emails suppressed by the rate limit, by reason."),
    c("scan_inventory_failures_total", true, "Failed inventory scans, by scan type."),
    c("scan_inventory_success_total", true, "Successful inventory scans, by scan type."),
];

/// Give every catalogued metric its `# HELP` text. Call once, after the global
/// recorder is installed (a description sent before that goes to the no-op
/// recorder and is lost).
pub fn describe_all() {
    for m in CATALOG {
        match m.kind {
            Kind::Counter => describe_counter!(m.name, m.help),
            Kind::Gauge => describe_gauge!(m.name, m.help),
            Kind::Histogram => describe_histogram!(m.name, m.help),
        }
    }
}

/// Register every counter without labels at 0, so it is exported (and
/// `rate()` sees its first increment) before the first event.
pub fn zero_unlabelled_counters() {
    for m in CATALOG
        .iter()
        .filter(|m| m.kind == Kind::Counter && !m.labelled)
    {
        counter!(m.name).increment(0);
    }
}

#[cfg(ak_test_shard = "services-1")]
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::Path;

    #[test]
    fn catalog_is_sorted_and_unique() {
        let names: Vec<&str> = CATALOG.iter().map(|m| m.name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            names, sorted,
            "CATALOG must be sorted by name, without duplicates"
        );
    }

    #[test]
    fn every_entry_has_help_and_counters_end_in_total() {
        for m in CATALOG {
            assert!(m.help.len() > 10, "{} needs a real help text", m.name);
            if m.kind == Kind::Counter {
                assert!(
                    m.name.ends_with("_total"),
                    "counter {} must end in _total",
                    m.name
                );
            }
        }
    }

    /// The source of `file` up to its first test module.
    fn production_part(text: &str) -> &str {
        let lines: Vec<&str> = text.lines().collect();
        let mut offset = 0;
        for (i, line) in lines.iter().enumerate() {
            if line.trim() == "#[cfg(test)]"
                && lines[i + 1..]
                    .iter()
                    .find(|l| !l.trim().starts_with("#["))
                    .is_some_and(|l| {
                        l.trim_start().starts_with("mod ") || l.trim_start().starts_with("pub mod ")
                    })
            {
                return &text[..offset];
            }
            offset += line.len() + 1;
        }
        text
    }

    /// Every metric name recorded in `dir`, and whether any of its calls
    /// passes labels (a `=>` between the name and the closing parenthesis).
    fn recorded_names(dir: &Path, out: &mut BTreeMap<String, bool>) {
        let macro_call = regex::Regex::new(
            r#"(?s)(?:counter|gauge|histogram)!\(\s*"([a-z_]+)"\s*(,[^;]*?)?\)\s*\."#,
        )
        .unwrap();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                recorded_names(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                for cap in macro_call.captures_iter(production_part(&text)) {
                    let labelled = cap.get(2).is_some_and(|m| m.as_str().contains("=>"));
                    *out.entry(cap[1].to_string()).or_default() |= labelled;
                }
            }
        }
    }

    #[test]
    fn every_recorded_metric_is_catalogued() {
        let mut recorded = BTreeMap::new();
        recorded_names(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut recorded,
        );
        assert!(
            recorded.len() > 50,
            "the source scan found only {} metrics",
            recorded.len()
        );
        let catalogued: BTreeMap<&str, &MetricDef> = CATALOG.iter().map(|m| (m.name, m)).collect();
        let missing: Vec<&String> = recorded
            .keys()
            .filter(|n| !catalogued.contains_key(n.as_str()))
            .collect();
        assert!(
            missing.is_empty(),
            "metrics recorded without a CATALOG entry (add them to services/metrics_catalog.rs): {missing:?}"
        );
        // A counter marked unlabelled is pre-registered without labels; if the
        // code records it with labels, that would export a stray extra series.
        let wrong: Vec<&String> = recorded
            .iter()
            .filter(|(n, labelled)| **labelled && !catalogued[n.as_str()].labelled)
            .map(|(n, _)| n)
            .collect();
        assert!(
            wrong.is_empty(),
            "metrics recorded with labels but catalogued as unlabelled: {wrong:?}"
        );
    }

    #[test]
    fn descriptions_render_as_help_lines() {
        let recorder = crate::services::metrics_service::prometheus_builder().build_recorder();
        let handle = recorder.handle();
        metrics::with_local_recorder(&recorder, || {
            describe_all();
            zero_unlabelled_counters();
        });
        let text = handle.render();
        assert!(
            text.contains("# HELP ak_http_header_read_timeouts_total HTTP connections closed"),
            "{text}"
        );
        assert!(
            text.contains("ak_oci_manifests_reconcile_failures_total 0"),
            "{text}"
        );
    }
}
