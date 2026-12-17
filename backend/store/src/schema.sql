-- Transient relational projection of the Arsenal data model. Never opened on disk.

CREATE TABLE "advisory_deltas" (
    "id" INTEGER NOT NULL,
    "ecosystem" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "advisory_ids" TEXT NOT NULL DEFAULT ('[]') CHECK (("advisory_ids" IS NULL OR json_valid("advisory_ids"))),
    "attempts" INTEGER NOT NULL DEFAULT (0),
    "detected_at" TEXT NOT NULL DEFAULT (clock_time()),
    "processed_at" TEXT,
    CONSTRAINT "advisory_deltas_ecosystem_name_key" UNIQUE (ecosystem, name),
    CONSTRAINT "advisory_deltas_pkey" PRIMARY KEY (id)
);

CREATE TABLE "age_gate_reviews" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "package_name" TEXT NOT NULL,
    "package_version" TEXT NOT NULL,
    "upstream_published_at" TEXT,
    "status" TEXT NOT NULL,
    "requested_at" TEXT NOT NULL DEFAULT (clock_time()),
    "reviewed_by" TEXT,
    "reviewed_at" TEXT,
    "review_reason" TEXT,
    "request_count" INTEGER NOT NULL DEFAULT (1),
    "last_requested_at" TEXT NOT NULL DEFAULT (clock_time()),
    "basis_mode" TEXT,
    "basis_upstream_fingerprint" TEXT,
    "instance_locked" INTEGER NOT NULL DEFAULT (false) CHECK ("instance_locked" IN (0,1)),
    CONSTRAINT "age_gate_reviews_basis_mode_check" CHECK ((basis_mode IN ('upstream_publish_time', 'first_seen'))),
    CONSTRAINT "age_gate_reviews_pkey" PRIMARY KEY (id),
    CONSTRAINT "age_gate_reviews_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "age_gate_reviews_repository_id_package_name_package_version_key" UNIQUE (repository_id, package_name, package_version),
    CONSTRAINT "age_gate_reviews_reviewed_by_fkey" FOREIGN KEY (reviewed_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "age_gate_reviews_status_check" CHECK ((status IN ('pending', 'approved', 'rejected')))
);

CREATE TABLE "age_gate_version_observations" (
    "repository_id" TEXT NOT NULL,
    "upstream_fingerprint" TEXT NOT NULL,
    "package_name" TEXT NOT NULL,
    "package_version" TEXT NOT NULL,
    "first_seen_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "age_gate_version_observations_pkey" PRIMARY KEY (repository_id, upstream_fingerprint, package_name, package_version),
    CONSTRAINT "age_gate_version_observations_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "alert_state" (
    "service_name" TEXT NOT NULL,
    "current_status" TEXT NOT NULL DEFAULT ('healthy'),
    "consecutive_failures" INTEGER NOT NULL DEFAULT (0),
    "last_alert_sent_at" TEXT,
    "suppressed_until" TEXT,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "alert_state_pkey" PRIMARY KEY (service_name)
);

CREATE TABLE "api_token_repositories" (
    "token_id" TEXT NOT NULL,
    "repo_id" TEXT NOT NULL,
    CONSTRAINT "api_token_repositories_pkey" PRIMARY KEY (token_id, repo_id),
    CONSTRAINT "api_token_repositories_repo_id_fkey" FOREIGN KEY (repo_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "api_token_repositories_token_id_fkey" FOREIGN KEY (token_id) REFERENCES api_tokens(id) ON DELETE CASCADE
);

CREATE TABLE "api_tokens" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "user_id" TEXT NOT NULL,
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "token_hash" TEXT NOT NULL CHECK (length("token_hash") <= 255),
    "token_prefix" TEXT NOT NULL CHECK (length("token_prefix") <= 8),
    "scopes" TEXT NOT NULL CHECK (("scopes" IS NULL OR json_valid("scopes"))),
    "expires_at" TEXT,
    "last_used_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "created_by_user_id" TEXT,
    "description" TEXT,
    "repo_selector" TEXT CHECK (("repo_selector" IS NULL OR json_valid("repo_selector"))),
    "revoked_at" TEXT,
    "last_used_ip" TEXT,
    "last_used_user_agent" TEXT,
    "repository_restricted" INTEGER NOT NULL DEFAULT (false) CHECK ("repository_restricted" IN (0,1)),
    CONSTRAINT "api_tokens_created_by_user_id_fkey" FOREIGN KEY (created_by_user_id) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "api_tokens_pkey" PRIMARY KEY (id),
    CONSTRAINT "api_tokens_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "artifact_health_scores" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "health_score" INTEGER NOT NULL DEFAULT (100),
    "health_grade" TEXT NOT NULL DEFAULT ('A') CHECK (length("health_grade") <= 1),
    "security_score" INTEGER,
    "license_score" INTEGER,
    "quality_score" INTEGER,
    "metadata_score" INTEGER,
    "total_issues" INTEGER NOT NULL DEFAULT (0),
    "critical_issues" INTEGER NOT NULL DEFAULT (0),
    "checks_passed" INTEGER NOT NULL DEFAULT (0),
    "checks_total" INTEGER NOT NULL DEFAULT (0),
    "last_checked_at" TEXT,
    "calculated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "artifact_health_scores_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "artifact_health_scores_artifact_id_key" UNIQUE (artifact_id),
    CONSTRAINT "artifact_health_scores_health_grade_check" CHECK ((health_grade IN ('A', 'B', 'C', 'D', 'F'))),
    CONSTRAINT "artifact_health_scores_health_score_check" CHECK (((health_score >= 0) AND (health_score <= 100))),
    CONSTRAINT "artifact_health_scores_license_score_check" CHECK (((license_score >= 0) AND (license_score <= 100))),
    CONSTRAINT "artifact_health_scores_metadata_score_check" CHECK (((metadata_score >= 0) AND (metadata_score <= 100))),
    CONSTRAINT "artifact_health_scores_pkey" PRIMARY KEY (id),
    CONSTRAINT "artifact_health_scores_quality_score_check" CHECK (((quality_score >= 0) AND (quality_score <= 100))),
    CONSTRAINT "artifact_health_scores_security_score_check" CHECK (((security_score >= 0) AND (security_score <= 100)))
);

CREATE TABLE "artifact_labels" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "label_key" TEXT NOT NULL CHECK (length("label_key") <= 128),
    "label_value" TEXT NOT NULL DEFAULT ('') CHECK (length("label_value") <= 256),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "artifact_labels_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "artifact_labels_artifact_id_label_key_key" UNIQUE (artifact_id, label_key),
    CONSTRAINT "artifact_labels_pkey" PRIMARY KEY (id)
);

CREATE TABLE "artifact_metadata" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "format" TEXT NOT NULL CHECK (length("format") <= 50),
    "metadata" TEXT NOT NULL CHECK (("metadata" IS NULL OR json_valid("metadata"))),
    "properties" TEXT NOT NULL DEFAULT ('{}') CHECK (("properties" IS NULL OR json_valid("properties"))),
    CONSTRAINT "artifact_metadata_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "artifact_metadata_artifact_id_key" UNIQUE (artifact_id),
    CONSTRAINT "artifact_metadata_pkey" PRIMARY KEY (id)
);

CREATE TABLE "artifact_versions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "path" TEXT NOT NULL CHECK (length("path") <= 2048),
    "revision" INTEGER NOT NULL,
    "version_label" TEXT CHECK (length("version_label") <= 255),
    "name" TEXT NOT NULL CHECK (length("name") <= 512),
    "size_bytes" INTEGER NOT NULL,
    "checksum_sha256" TEXT NOT NULL CHECK (length("checksum_sha256") <= 64),
    "checksum_sha1" TEXT CHECK (length("checksum_sha1") <= 40),
    "checksum_md5" TEXT CHECK (length("checksum_md5") <= 32),
    "content_type" TEXT NOT NULL CHECK (length("content_type") <= 255),
    "storage_key" TEXT NOT NULL CHECK (length("storage_key") <= 2048),
    "uploaded_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "artifact_versions_pkey" PRIMARY KEY (id),
    CONSTRAINT "artifact_versions_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "artifact_versions_repository_id_path_revision_key" UNIQUE (repository_id, path, revision),
    CONSTRAINT "artifact_versions_uploaded_by_fkey" FOREIGN KEY (uploaded_by) REFERENCES users(id) ON DELETE SET NULL
);

CREATE TABLE "artifacts" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "path" TEXT NOT NULL CHECK (length("path") <= 2048),
    "name" TEXT NOT NULL CHECK (length("name") <= 512),
    "version" TEXT CHECK (length("version") <= 255),
    "size_bytes" INTEGER NOT NULL,
    "checksum_sha256" TEXT NOT NULL CHECK (length("checksum_sha256") <= 64),
    "checksum_md5" TEXT CHECK (length("checksum_md5") <= 32),
    "checksum_sha1" TEXT CHECK (length("checksum_sha1") <= 40),
    "content_type" TEXT NOT NULL CHECK (length("content_type") <= 255),
    "storage_key" TEXT NOT NULL CHECK (length("storage_key") <= 2048),
    "is_deleted" INTEGER NOT NULL DEFAULT (false) CHECK ("is_deleted" IN (0,1)),
    "uploaded_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "quarantine_status" TEXT CHECK (length("quarantine_status") <= 20),
    "quarantine_until" TEXT,
    "search_vector" TEXT,
    "quarantine_reason" TEXT,
    "origin" TEXT DEFAULT ('{}') CHECK (("origin" IS NULL OR json_valid("origin"))),
    "deleted_at" TEXT,
    "quarantine_source" TEXT,
    CONSTRAINT "artifacts_pkey" PRIMARY KEY (id),
    CONSTRAINT "artifacts_quarantine_status_check" CHECK (((quarantine_status) IN ('unscanned', 'clean', 'flagged', 'quarantined', 'released', 'rejected'))),
    CONSTRAINT "artifacts_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "artifacts_repository_id_path_key" UNIQUE (repository_id, path),
    CONSTRAINT "artifacts_uploaded_by_fkey" FOREIGN KEY (uploaded_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "ck_artifacts_quarantine_source" CHECK (((quarantine_source IS NULL) OR (quarantine_source IN ('upload', 'admin', 'scan_policy'))))
);

CREATE TABLE "audit_log" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "user_id" TEXT,
    "action" TEXT NOT NULL CHECK (length("action") <= 100),
    "resource_type" TEXT NOT NULL CHECK (length("resource_type") <= 100),
    "resource_id" TEXT,
    "details" TEXT CHECK (("details" IS NULL OR json_valid("details"))),
    "ip_address" TEXT CHECK (length("ip_address") <= 45),
    "correlation_id" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "audit_log_correlation_id_len" CHECK ((octet_length(correlation_id) <= 256)),
    CONSTRAINT "audit_log_pkey" PRIMARY KEY (id),
    CONSTRAINT "audit_log_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE SET NULL
);

CREATE TABLE "backup_jobs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "backup_type" TEXT NOT NULL CHECK ("backup_type" IN ('full','incremental','metadata_only','metadata')),
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK ("status" IN ('pending','in_progress','completed','failed','cancelled')),
    "storage_destination" TEXT NOT NULL CHECK (length("storage_destination") <= 2048),
    "include_repositories" TEXT CHECK (("include_repositories" IS NULL OR json_valid("include_repositories"))),
    "include_metadata" INTEGER NOT NULL DEFAULT (true) CHECK ("include_metadata" IN (0,1)),
    "include_configs" INTEGER NOT NULL DEFAULT (true) CHECK ("include_configs" IN (0,1)),
    "compression" TEXT NOT NULL DEFAULT ('gzip') CHECK (length("compression") <= 20),
    "encryption_enabled" INTEGER NOT NULL DEFAULT (false) CHECK ("encryption_enabled" IN (0,1)),
    "encryption_key_id" TEXT CHECK (length("encryption_key_id") <= 255),
    "total_size_bytes" INTEGER,
    "files_count" INTEGER,
    "started_at" TEXT,
    "completed_at" TEXT,
    "error_message" TEXT,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "backup_jobs_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "backup_jobs_pkey" PRIMARY KEY (id)
);

CREATE TABLE "backup_schedule_runs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "schedule_id" TEXT NOT NULL,
    "scheduled_for" TEXT NOT NULL,
    "claimed_by" TEXT NOT NULL,
    "claim_token" TEXT NOT NULL,
    "claim_expires_at" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('running'),
    "backup_id" TEXT,
    "error_message" TEXT,
    "started_at" TEXT NOT NULL DEFAULT (clock_time()),
    "completed_at" TEXT,
    CONSTRAINT "backup_schedule_runs_backup_id_fkey" FOREIGN KEY (backup_id) REFERENCES backups(id) ON DELETE SET NULL,
    CONSTRAINT "backup_schedule_runs_pkey" PRIMARY KEY (id),
    CONSTRAINT "backup_schedule_runs_schedule_id_fkey" FOREIGN KEY (schedule_id) REFERENCES backup_schedules(id) ON DELETE CASCADE,
    CONSTRAINT "backup_schedule_runs_schedule_id_scheduled_for_key" UNIQUE (schedule_id, scheduled_for),
    CONSTRAINT "backup_schedule_runs_status_check" CHECK ((status IN ('running', 'completed', 'failed'))),
    CONSTRAINT "backup_schedule_runs_terminal_state" CHECK ((((status = 'running') AND (completed_at IS NULL)) OR ((status IN ('completed', 'failed')) AND (completed_at IS NOT NULL))))
);

CREATE TABLE "backup_schedules" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "backup_type" TEXT NOT NULL CHECK ("backup_type" IN ('full','incremental','metadata_only','metadata')),
    "cron_expression" TEXT NOT NULL CHECK (length("cron_expression") <= 100),
    "storage_destination" TEXT NOT NULL CHECK (length("storage_destination") <= 2048),
    "include_repositories" TEXT CHECK (("include_repositories" IS NULL OR json_valid("include_repositories"))),
    "retention_days" INTEGER NOT NULL DEFAULT (30),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "last_run_at" TEXT,
    "next_run_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "backup_schedules_name_key" UNIQUE (name),
    CONSTRAINT "backup_schedules_pkey" PRIMARY KEY (id)
);

CREATE TABLE "backups" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "backup_type" TEXT NOT NULL CHECK ("backup_type" IN ('full','incremental','metadata_only','metadata')),
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK ("status" IN ('pending','in_progress','completed','failed','cancelled')),
    "storage_path" TEXT CHECK (length("storage_path") <= 2048),
    "size_bytes" INTEGER,
    "artifact_count" INTEGER,
    "started_at" TEXT,
    "completed_at" TEXT,
    "error_message" TEXT,
    "metadata" TEXT CHECK (("metadata" IS NULL OR json_valid("metadata"))),
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "payload_checksum" TEXT,
    CONSTRAINT "backups_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "backups_pkey" PRIMARY KEY (id)
);

CREATE TABLE "build_artifacts" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "build_id" TEXT NOT NULL,
    "module_name" TEXT CHECK (length("module_name") <= 255),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "path" TEXT NOT NULL,
    "checksum_sha256" TEXT NOT NULL CHECK (length("checksum_sha256") <= 64),
    "size_bytes" INTEGER NOT NULL DEFAULT (0),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "build_artifacts_build_id_fkey" FOREIGN KEY (build_id) REFERENCES builds(id) ON DELETE CASCADE,
    CONSTRAINT "build_artifacts_pkey" PRIMARY KEY (id)
);

CREATE TABLE "builds" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "build_number" INTEGER NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK (length("status") <= 50),
    "started_at" TEXT,
    "finished_at" TEXT,
    "duration_ms" INTEGER,
    "agent" TEXT CHECK (length("agent") <= 255),
    "artifact_count" INTEGER DEFAULT (0),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "vcs_url" TEXT,
    "vcs_revision" TEXT CHECK (length("vcs_revision") <= 255),
    "vcs_branch" TEXT CHECK (length("vcs_branch") <= 255),
    "vcs_message" TEXT,
    "metadata" TEXT CHECK (("metadata" IS NULL OR json_valid("metadata"))),
    "created_by" TEXT,
    CONSTRAINT "builds_pkey" PRIMARY KEY (id)
);

CREATE TABLE "bundle_items" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "job_id" TEXT NOT NULL,
    "repository_key" TEXT NOT NULL,
    "logical_path" TEXT NOT NULL,
    "sha256" TEXT NOT NULL,
    "size_bytes" INTEGER NOT NULL,
    "blob_path" TEXT NOT NULL,
    "volume" INTEGER NOT NULL DEFAULT (1),
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "artifact_id" TEXT,
    "error_message" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "bundle_items_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE SET NULL,
    CONSTRAINT "bundle_items_job_id_fkey" FOREIGN KEY (job_id) REFERENCES bundle_jobs(id) ON DELETE CASCADE,
    CONSTRAINT "bundle_items_job_id_repository_key_logical_path_key" UNIQUE (job_id, repository_key, logical_path),
    CONSTRAINT "bundle_items_pkey" PRIMARY KEY (id),
    CONSTRAINT "bundle_items_sha256_check" CHECK ((sha256 REGEXP '^[0-9a-f]{64}$')),
    CONSTRAINT "bundle_items_size_bytes_check" CHECK ((size_bytes >= 0)),
    CONSTRAINT "bundle_items_status_check" CHECK ((status IN ('pending', 'verified', 'committed', 'skipped', 'conflict', 'failed'))),
    CONSTRAINT "bundle_items_volume_check" CHECK ((volume >= 1))
);

CREATE TABLE "bundle_jobs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "direction" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "bundle_id" TEXT,
    "manifest_schema_version" INTEGER,
    "manifest_sha256" TEXT,
    "bundle_kind" TEXT NOT NULL DEFAULT ('full'),
    "stream_id" TEXT,
    "sequence_number" INTEGER,
    "media_profile" TEXT,
    "volume_count" INTEGER,
    "media_control_number" TEXT,
    "repository_keys" TEXT NOT NULL DEFAULT ('[]') CHECK (("repository_keys" IS NULL OR json_valid("repository_keys"))),
    "storage_key" TEXT,
    "config" TEXT NOT NULL DEFAULT ('{}') CHECK (("config" IS NULL OR json_valid("config"))),
    "total_items" INTEGER NOT NULL DEFAULT (0),
    "completed_items" INTEGER NOT NULL DEFAULT (0),
    "failed_items" INTEGER NOT NULL DEFAULT (0),
    "skipped_items" INTEGER NOT NULL DEFAULT (0),
    "total_bytes" INTEGER NOT NULL DEFAULT (0),
    "transferred_bytes" INTEGER NOT NULL DEFAULT (0),
    "error_summary" TEXT,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "started_at" TEXT,
    "finished_at" TEXT,
    CONSTRAINT "bundle_jobs_bundle_kind_check" CHECK ((bundle_kind IN ('full', 'baseline', 'cumulative'))),
    CONSTRAINT "bundle_jobs_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "bundle_jobs_direction_check" CHECK ((direction IN ('export', 'import'))),
    CONSTRAINT "bundle_jobs_manifest_sha256_check" CHECK ((manifest_sha256 REGEXP '^[0-9a-f]{64}$')),
    CONSTRAINT "bundle_jobs_pkey" PRIMARY KEY (id),
    CONSTRAINT "bundle_jobs_sequence_number_check" CHECK ((sequence_number >= 1)),
    CONSTRAINT "bundle_jobs_status_check" CHECK ((status IN ('pending', 'running', 'verifying', 'committing', 'completed', 'failed', 'cancelled'))),
    CONSTRAINT "bundle_jobs_volume_count_check" CHECK ((volume_count >= 1))
);

CREATE TABLE "bundle_scan_evidence" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "job_id" TEXT NOT NULL,
    "bundle_id" TEXT NOT NULL,
    "manifest_entry_index" INTEGER NOT NULL,
    "artifact_sha256" TEXT NOT NULL,
    "scanner" TEXT NOT NULL,
    "scanner_version" TEXT,
    "vulnerability_db_version" TEXT,
    "scanned_at" TEXT NOT NULL,
    "signer_key_id" TEXT,
    "signer_fingerprint" TEXT,
    "verdict" TEXT NOT NULL CHECK (("verdict" IS NULL OR json_valid("verdict"))),
    "evidence_path" TEXT,
    "imported_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "bundle_scan_evidence_artifact_sha256_check" CHECK ((artifact_sha256 REGEXP '^[0-9a-f]{64}$')),
    CONSTRAINT "bundle_scan_evidence_job_id_fkey" FOREIGN KEY (job_id) REFERENCES bundle_jobs(id) ON DELETE CASCADE,
    CONSTRAINT "bundle_scan_evidence_job_id_manifest_entry_index_key" UNIQUE (job_id, manifest_entry_index),
    CONSTRAINT "bundle_scan_evidence_manifest_entry_index_check" CHECK ((manifest_entry_index >= 0)),
    CONSTRAINT "bundle_scan_evidence_pkey" PRIMARY KEY (id)
);

CREATE TABLE "chunk_availability" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "peer_instance_id" TEXT NOT NULL,
    "artifact_id" TEXT NOT NULL,
    "chunk_bitmap" BLOB NOT NULL,
    "total_chunks" INTEGER NOT NULL,
    "available_chunks" INTEGER NOT NULL,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "chunk_availability_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "chunk_availability_peer_instance_id_artifact_id_key" UNIQUE (peer_instance_id, artifact_id),
    CONSTRAINT "chunk_availability_peer_instance_id_fkey" FOREIGN KEY (peer_instance_id) REFERENCES peer_instances(id) ON DELETE CASCADE,
    CONSTRAINT "chunk_availability_pkey" PRIMARY KEY (id)
);

CREATE TABLE "ci_oidc_identity_mappings" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "provider_id" TEXT NOT NULL,
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "priority" INTEGER NOT NULL DEFAULT (100),
    "claim_filters" TEXT NOT NULL DEFAULT ('{}') CHECK (("claim_filters" IS NULL OR json_valid("claim_filters"))),
    "allowed_repo_ids" TEXT CHECK (("allowed_repo_ids" IS NULL OR json_valid("allowed_repo_ids"))),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "group_binding_ids" TEXT CHECK (("group_binding_ids" IS NULL OR json_valid("group_binding_ids"))),
    CONSTRAINT "ci_oidc_identity_mappings_pkey" PRIMARY KEY (id),
    CONSTRAINT "ci_oidc_identity_mappings_provider_id_fkey" FOREIGN KEY (provider_id) REFERENCES ci_oidc_providers(id) ON DELETE CASCADE
);

CREATE TABLE "ci_oidc_providers" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "provider_type" TEXT NOT NULL DEFAULT ('generic') CHECK (length("provider_type") <= 50),
    "issuer_url" TEXT NOT NULL,
    "audience" TEXT NOT NULL DEFAULT ('artifact-keeper'),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "key_source" TEXT NOT NULL DEFAULT ('discovery') CHECK (length("key_source") <= 16),
    "static_jwks" TEXT CHECK (("static_jwks" IS NULL OR json_valid("static_jwks"))),
    "token_ttl_secs" INTEGER NOT NULL DEFAULT (900),
    CONSTRAINT "ci_oidc_providers_key_source_check" CHECK (((key_source) IN ('discovery', 'static'))),
    CONSTRAINT "ci_oidc_providers_pkey" PRIMARY KEY (id),
    CONSTRAINT "ci_oidc_providers_static_jwks_check" CHECK ((((key_source) = 'static') = (static_jwks IS NOT NULL))),
    CONSTRAINT "ci_oidc_providers_token_ttl_secs_check" CHECK (((token_ttl_secs >= 60) AND (token_ttl_secs <= 3600)))
);

CREATE TABLE "ci_oidc_service_account_rekey_log" (
    "id" INTEGER PRIMARY KEY AUTOINCREMENT,
    "user_id" TEXT NOT NULL,
    "username" TEXT NOT NULL CHECK (length("username") <= 255),
    "previous_external_id" TEXT CHECK (length("previous_external_id") <= 512),
    "new_external_id" TEXT CHECK (length("new_external_id") <= 512),
    "mapping_id" TEXT,
    "outcome" TEXT NOT NULL,
    "recorded_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "ci_oidc_service_account_rekey_log_outcome_check" CHECK ((outcome IN ('rewritten', 'skipped_orphaned', 'skipped_ambiguous', 'adopted')))
);

CREATE TABLE "compat_access_tokens" (
    "token_id" TEXT NOT NULL,
    "user_id" TEXT NOT NULL,
    "scope" TEXT NOT NULL,
    "groups" TEXT CHECK (("groups" IS NULL OR json_valid("groups"))),
    "description" TEXT,
    "audience" TEXT,
    "refreshable" INTEGER NOT NULL DEFAULT (false) CHECK ("refreshable" IN (0,1)),
    "reference_token_id" TEXT,
    "issued_at" TEXT NOT NULL DEFAULT (clock_time()),
    "expires_at" TEXT,
    "revoked_at" TEXT,
    "force_revocable" INTEGER NOT NULL DEFAULT (false) CHECK ("force_revocable" IN (0,1)),
    "refresh_hash" TEXT,
    "cap_at" TEXT,
    "ceiling_scopes" TEXT CHECK (("ceiling_scopes" IS NULL OR json_valid("ceiling_scopes"))),
    "ceiling_repos" TEXT CHECK (("ceiling_repos" IS NULL OR json_valid("ceiling_repos"))),
    CONSTRAINT "compat_access_tokens_pkey" PRIMARY KEY (token_id),
    CONSTRAINT "compat_access_tokens_reference_token_id_fkey" FOREIGN KEY (reference_token_id) REFERENCES api_tokens(id) ON DELETE SET NULL,
    CONSTRAINT "compat_access_tokens_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "compat_af_replications" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "url" TEXT,
    "username" TEXT,
    "password_enc" BLOB,
    "enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("enabled" IN (0,1)),
    "cron_exp" TEXT,
    "sync_deletes" INTEGER NOT NULL DEFAULT (false) CHECK ("sync_deletes" IN (0,1)),
    "sync_properties" INTEGER NOT NULL DEFAULT (true) CHECK ("sync_properties" IN (0,1)),
    "sync_statistics" INTEGER NOT NULL DEFAULT (false) CHECK ("sync_statistics" IN (0,1)),
    "socket_timeout_millis" INTEGER NOT NULL DEFAULT (15000),
    "replication_key" TEXT NOT NULL,
    "enable_event_replication" INTEGER NOT NULL DEFAULT (false) CHECK ("enable_event_replication" IN (0,1)),
    "path_prefix" TEXT,
    "include_path_prefix_pattern" TEXT,
    "exclude_path_prefix_pattern" TEXT,
    "disable_proxy" INTEGER NOT NULL DEFAULT (false) CHECK ("disable_proxy" IN (0,1)),
    "check_binary_existence" INTEGER NOT NULL DEFAULT (false) CHECK ("check_binary_existence" IN (0,1)),
    "last_status" TEXT NOT NULL DEFAULT ('never_run'),
    "last_completed" TEXT,
    "target_status" TEXT NOT NULL DEFAULT ('{}') CHECK (("target_status" IS NULL OR json_valid("target_status"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_af_replications_pkey" PRIMARY KEY (id),
    CONSTRAINT "compat_replications_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_ax_environments" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "project_id" TEXT,
    "name" TEXT NOT NULL,
    "builtin" INTEGER NOT NULL DEFAULT (false) CHECK ("builtin" IN (0,1)),
    "position" INTEGER NOT NULL DEFAULT (0),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_ax_environments_pkey" PRIMARY KEY (id),
    CONSTRAINT "compat_ax_environments_project_id_fkey" FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);

CREATE TABLE "compat_ax_iam_roles" (
    "user_id" TEXT NOT NULL,
    "iam_role" TEXT NOT NULL,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_ax_iam_roles_pkey" PRIMARY KEY (user_id),
    CONSTRAINT "compat_ax_iam_roles_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "compat_ax_ldap_groups" (
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "enabled_ldap" TEXT NOT NULL CHECK (length("enabled_ldap") <= 255),
    "strategy" TEXT NOT NULL DEFAULT ('STATIC') CHECK (length("strategy") <= 32),
    "doc" TEXT NOT NULL DEFAULT ('{}') CHECK (("doc" IS NULL OR json_valid("doc"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_ax_ldap_groups_enabled_ldap_fkey" FOREIGN KEY (enabled_ldap) REFERENCES ldap_configs(name) ON UPDATE CASCADE ON DELETE CASCADE,
    CONSTRAINT "compat_ax_ldap_groups_pkey" PRIMARY KEY (name)
);

CREATE TABLE "compat_ax_ldap_settings" (
    "ldap_config_id" TEXT NOT NULL,
    "doc" TEXT NOT NULL DEFAULT ('{}') CHECK (("doc" IS NULL OR json_valid("doc"))),
    CONSTRAINT "compat_ax_ldap_settings_ldap_config_id_fkey" FOREIGN KEY (ldap_config_id) REFERENCES ldap_configs(id) ON DELETE CASCADE,
    CONSTRAINT "compat_ax_ldap_settings_pkey" PRIMARY KEY (ldap_config_id)
);

CREATE TABLE "compat_ax_member_grants" (
    "project_id" TEXT NOT NULL,
    "principal_type" TEXT NOT NULL,
    "principal_id" TEXT NOT NULL,
    "target_type" TEXT NOT NULL,
    "target_id" TEXT NOT NULL,
    "added" TEXT NOT NULL DEFAULT ('[]') CHECK (("added" IS NULL OR json_valid("added"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_ax_member_grants_pkey" PRIMARY KEY (project_id, principal_type, principal_id, target_type, target_id),
    CONSTRAINT "compat_ax_member_grants_principal_type_check" CHECK ((principal_type IN ('user', 'group'))),
    CONSTRAINT "compat_ax_member_grants_project_id_fkey" FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
    CONSTRAINT "compat_ax_member_grants_target_type_check" CHECK ((target_type IN ('project', 'repository')))
);

CREATE TABLE "compat_ax_oidc_mappings" (
    "mapping_id" TEXT NOT NULL,
    "doc" TEXT NOT NULL DEFAULT ('{}') CHECK (("doc" IS NULL OR json_valid("doc"))),
    CONSTRAINT "compat_ax_oidc_mappings_mapping_id_fkey" FOREIGN KEY (mapping_id) REFERENCES ci_oidc_identity_mappings(id) ON DELETE CASCADE,
    CONSTRAINT "compat_ax_oidc_mappings_pkey" PRIMARY KEY (mapping_id)
);

CREATE TABLE "compat_ax_oidc_providers" (
    "provider_id" TEXT NOT NULL,
    "doc" TEXT NOT NULL DEFAULT ('{}') CHECK (("doc" IS NULL OR json_valid("doc"))),
    CONSTRAINT "compat_ax_oidc_providers_pkey" PRIMARY KEY (provider_id),
    CONSTRAINT "compat_ax_oidc_providers_provider_id_fkey" FOREIGN KEY (provider_id) REFERENCES ci_oidc_providers(id) ON DELETE CASCADE
);

CREATE TABLE "compat_ax_project_config" (
    "project_id" TEXT NOT NULL,
    "soft_limit" INTEGER NOT NULL DEFAULT (false) CHECK ("soft_limit" IN (0,1)),
    "admin_privileges" TEXT NOT NULL DEFAULT ('{}') CHECK (("admin_privileges" IS NULL OR json_valid("admin_privileges"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "storage_quota_email_notification" INTEGER NOT NULL DEFAULT (true) CHECK ("storage_quota_email_notification" IN (0,1)),
    CONSTRAINT "compat_ax_project_config_pkey" PRIMARY KEY (project_id),
    CONSTRAINT "compat_ax_project_config_project_id_fkey" FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);

CREATE TABLE "compat_ax_project_members" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "project_id" TEXT NOT NULL,
    "user_id" TEXT,
    "group_id" TEXT,
    "roles" TEXT NOT NULL DEFAULT ('[]') CHECK (("roles" IS NULL OR json_valid("roles"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_ax_project_members_check" CHECK (((user_id IS NULL) <> (group_id IS NULL))),
    CONSTRAINT "compat_ax_project_members_group_id_fkey" FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE,
    CONSTRAINT "compat_ax_project_members_pkey" PRIMARY KEY (id),
    CONSTRAINT "compat_ax_project_members_project_id_fkey" FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
    CONSTRAINT "compat_ax_project_members_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "compat_ax_repo_shares" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "target_project_id" TEXT,
    "read_only" INTEGER NOT NULL DEFAULT (false) CHECK ("read_only" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_ax_repo_shares_pkey" PRIMARY KEY (id),
    CONSTRAINT "compat_ax_repo_shares_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "compat_ax_repo_shares_target_project_id_fkey" FOREIGN KEY (target_project_id) REFERENCES projects(id) ON DELETE CASCADE
);

CREATE TABLE "compat_ax_roles" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "project_id" TEXT,
    "name" TEXT NOT NULL,
    "type" TEXT NOT NULL,
    "description" TEXT NOT NULL DEFAULT (''),
    "environments" TEXT NOT NULL DEFAULT ('[]') CHECK (("environments" IS NULL OR json_valid("environments"))),
    "actions" TEXT NOT NULL DEFAULT ('[]') CHECK (("actions" IS NULL OR json_valid("actions"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_ax_roles_pkey" PRIMARY KEY (id),
    CONSTRAINT "compat_ax_roles_project_id_fkey" FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
    CONSTRAINT "compat_ax_roles_type_check" CHECK ((type IN ('ADMIN', 'PREDEFINED', 'CUSTOM_GLOBAL', 'CUSTOM')))
);

CREATE TABLE "compat_ax_saml_settings" (
    "saml_config_id" TEXT NOT NULL,
    "doc" TEXT NOT NULL DEFAULT ('{}') CHECK (("doc" IS NULL OR json_valid("doc"))),
    CONSTRAINT "compat_ax_saml_settings_pkey" PRIMARY KEY (saml_config_id),
    CONSTRAINT "compat_ax_saml_settings_saml_config_id_fkey" FOREIGN KEY (saml_config_id) REFERENCES saml_configs(id) ON DELETE CASCADE
);

CREATE TABLE "compat_ax_transient_users" (
    "user_id" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_ax_transient_users_pkey" PRIMARY KEY (user_id),
    CONSTRAINT "compat_ax_transient_users_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "compat_build_info" (
    "name" TEXT NOT NULL,
    "number" TEXT NOT NULL,
    "started" TEXT NOT NULL,
    "body" TEXT NOT NULL CHECK (("body" IS NULL OR json_valid("body"))),
    "build_id" TEXT,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "repo" TEXT NOT NULL DEFAULT ('artifactory-build-info'),
    CONSTRAINT "compat_build_info_build_id_fkey" FOREIGN KEY (build_id) REFERENCES builds(id) ON DELETE SET NULL,
    CONSTRAINT "compat_build_info_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "compat_build_info_pkey" PRIMARY KEY (name, number, started)
);

CREATE TABLE "compat_client_checksums" (
    "repository_id" TEXT NOT NULL,
    "path" TEXT NOT NULL,
    "md5" TEXT,
    "sha1" TEXT,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "sha256" TEXT,
    CONSTRAINT "compat_client_checksums_pkey" PRIMARY KEY (repository_id, path),
    CONSTRAINT "compat_client_checksums_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_cu_policies" (
    "policy_key" TEXT NOT NULL,
    "item_type" TEXT NOT NULL,
    "enabled" INTEGER NOT NULL DEFAULT (false) CHECK ("enabled" IN (0,1)),
    "project_key" TEXT,
    "document" TEXT NOT NULL CHECK (("document" IS NULL OR json_valid("document"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_cu_policies_item_type_check" CHECK ((item_type IN ('package', 'artifact', 'build', 'releaseBundle'))),
    CONSTRAINT "compat_cu_policies_pkey" PRIMARY KEY (policy_key)
);

CREATE TABLE "compat_cu_runs" (
    "trigger_id" INTEGER PRIMARY KEY AUTOINCREMENT,
    "policy_key" TEXT NOT NULL,
    "item_type" TEXT NOT NULL,
    "dry_run" INTEGER NOT NULL DEFAULT (false) CHECK ("dry_run" IN (0,1)),
    "manual" INTEGER NOT NULL DEFAULT (true) CHECK ("manual" IN (0,1)),
    "status" TEXT NOT NULL DEFAULT ('RUNNING'),
    "stop_requested" INTEGER NOT NULL DEFAULT (false) CHECK ("stop_requested" IN (0,1)),
    "total_items" INTEGER NOT NULL DEFAULT (0),
    "cleaned_items" INTEGER NOT NULL DEFAULT (0),
    "failed_items" INTEGER NOT NULL DEFAULT (0),
    "bytes_processed" INTEGER NOT NULL DEFAULT (0),
    "candidates" TEXT NOT NULL DEFAULT ('[]') CHECK (("candidates" IS NULL OR json_valid("candidates"))),
    "report_path" TEXT,
    "started_at" TEXT NOT NULL DEFAULT (clock_time()),
    "finished_at" TEXT,
    CONSTRAINT "compat_cu_runs_status_check" CHECK ((status IN ('RUNNING', 'COMPLETED', 'FAILED', 'STOPPED')))
);

CREATE TABLE "compat_download_stats" (
    "repository_id" TEXT NOT NULL,
    "path" TEXT NOT NULL,
    "download_count" INTEGER NOT NULL DEFAULT (0),
    "last_downloaded" INTEGER NOT NULL DEFAULT (0),
    "last_downloaded_by" TEXT,
    "remote_download_count" INTEGER NOT NULL DEFAULT (0),
    "remote_last_downloaded" INTEGER NOT NULL DEFAULT (0),
    "remote_last_downloaded_by" TEXT,
    CONSTRAINT "compat_download_stats_pkey" PRIMARY KEY (repository_id, path),
    CONSTRAINT "compat_download_stats_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_event_deliveries" (
    "id" INTEGER PRIMARY KEY AUTOINCREMENT,
    "subscription_key" TEXT NOT NULL,
    "domain" TEXT NOT NULL,
    "event_type" TEXT NOT NULL,
    "data" TEXT NOT NULL CHECK (("data" IS NULL OR json_valid("data"))),
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "attempts" INTEGER NOT NULL DEFAULT (0),
    "next_attempt_at" TEXT NOT NULL DEFAULT (clock_time()),
    "last_error" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "delivered_at" TEXT,
    "jpd_origin" TEXT,
    "delivered_handlers" TEXT NOT NULL DEFAULT ('[]') CHECK (("delivered_handlers" IS NULL OR json_valid("delivered_handlers"))),
    CONSTRAINT "compat_event_deliveries_status_check" CHECK ((status IN ('pending', 'delivered', 'failed'))),
    CONSTRAINT "compat_event_deliveries_subscription_key_fkey" FOREIGN KEY (subscription_key) REFERENCES compat_event_subscriptions(key) ON UPDATE CASCADE ON DELETE CASCADE
);

CREATE TABLE "compat_event_subscription_secrets" (
    "subscription_key" TEXT NOT NULL,
    "handler_index" INTEGER NOT NULL,
    "name" TEXT NOT NULL,
    "secret_encrypted" BLOB NOT NULL,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_event_subscription_secrets_pkey" PRIMARY KEY (subscription_key, handler_index, name),
    CONSTRAINT "compat_event_subscription_secrets_subscription_key_fkey" FOREIGN KEY (subscription_key) REFERENCES compat_event_subscriptions(key) ON UPDATE CASCADE ON DELETE CASCADE
);

CREATE TABLE "compat_event_subscriptions" (
    "key" TEXT NOT NULL,
    "domain" TEXT NOT NULL,
    "event_types" TEXT NOT NULL DEFAULT ('[]') CHECK (("event_types" IS NULL OR json_valid("event_types"))),
    "enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("enabled" IN (0,1)),
    "project_key" TEXT,
    "document" TEXT NOT NULL CHECK (("document" IS NULL OR json_valid("document"))),
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_event_subscriptions_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "compat_event_subscriptions_pkey" PRIMARY KEY (key)
);

CREATE TABLE "compat_federation_files" (
    "name" TEXT NOT NULL,
    "body" BLOB NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_federation_files_pkey" PRIMARY KEY (name)
);

CREATE TABLE "compat_fmt_client_checksums" (
    "repository_id" TEXT NOT NULL,
    "path" TEXT NOT NULL,
    "algo" TEXT NOT NULL,
    "value" TEXT,
    CONSTRAINT "compat_fmt_client_checksums_algo_check" CHECK ((algo IN ('sha1', 'md5', 'sha256', 'sha512'))),
    CONSTRAINT "compat_fmt_client_checksums_pkey" PRIMARY KEY (repository_id, path, algo),
    CONSTRAINT "compat_fmt_client_checksums_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_fmt_index_state" (
    "repository_id" TEXT NOT NULL,
    "scope" TEXT NOT NULL DEFAULT (''),
    "dirty_at" TEXT NOT NULL DEFAULT (clock_time()),
    "built_at" TEXT,
    CONSTRAINT "compat_fmt_index_state_pkey" PRIMARY KEY (repository_id, scope),
    CONSTRAINT "compat_fmt_index_state_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_fmt_keypair_names" (
    "pair_name" TEXT NOT NULL,
    "signing_key_id" TEXT NOT NULL,
    "alias" TEXT NOT NULL DEFAULT (''),
    "passphrase_enc" BLOB,
    CONSTRAINT "compat_fmt_keypair_names_pkey" PRIMARY KEY (pair_name),
    CONSTRAINT "compat_fmt_keypair_names_signing_key_id_fkey" FOREIGN KEY (signing_key_id) REFERENCES signing_keys(id) ON DELETE CASCADE,
    CONSTRAINT "compat_fmt_keypair_names_signing_key_id_key" UNIQUE (signing_key_id)
);

CREATE TABLE "compat_fmt_luarocks_uploads" (
    "id" INTEGER PRIMARY KEY AUTOINCREMENT,
    "repository_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "version" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_fmt_luarocks_uploads_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "compat_fmt_luarocks_uploads_repository_id_name_version_key" UNIQUE (repository_id, name, version)
);

CREATE TABLE "compat_group_config" (
    "group_id" TEXT NOT NULL,
    "auto_join" INTEGER NOT NULL DEFAULT (false) CHECK ("auto_join" IN (0,1)),
    "admin_privileges" INTEGER NOT NULL DEFAULT (false) CHECK ("admin_privileges" IN (0,1)),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_group_config_group_id_fkey" FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE,
    CONSTRAINT "compat_group_config_pkey" PRIMARY KEY (group_id)
);

CREATE TABLE "compat_lc_bundle_artifacts" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "bundle_id" TEXT NOT NULL,
    "position" INTEGER NOT NULL DEFAULT (0),
    "source_repository_key" TEXT NOT NULL,
    "source_path" TEXT NOT NULL,
    "sha256" TEXT NOT NULL,
    "sha1" TEXT,
    "md5" TEXT,
    "size_bytes" INTEGER NOT NULL DEFAULT (0),
    "storage_key" TEXT NOT NULL,
    "content_type" TEXT,
    "package_type" TEXT NOT NULL DEFAULT ('generic'),
    "package_name" TEXT,
    "package_version" TEXT,
    "properties" TEXT NOT NULL DEFAULT ('{}') CHECK (("properties" IS NULL OR json_valid("properties"))),
    "build_refs" TEXT NOT NULL DEFAULT ('[]') CHECK (("build_refs" IS NULL OR json_valid("build_refs"))),
    "bundle_artifact_id" TEXT,
    CONSTRAINT "compat_lc_bundle_artifacts_bundle_artifact_id_fkey" FOREIGN KEY (bundle_artifact_id) REFERENCES artifacts(id) ON DELETE SET NULL,
    CONSTRAINT "compat_lc_bundle_artifacts_bundle_id_fkey" FOREIGN KEY (bundle_id) REFERENCES compat_lc_bundles(id) ON DELETE CASCADE,
    CONSTRAINT "compat_lc_bundle_artifacts_bundle_id_source_repository_key__key" UNIQUE (bundle_id, source_repository_key, source_path),
    CONSTRAINT "compat_lc_bundle_artifacts_pkey" PRIMARY KEY (id)
);

CREATE TABLE "compat_lc_bundles" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_key" TEXT NOT NULL,
    "project_key" TEXT,
    "name" TEXT NOT NULL,
    "version" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('COMPLETED'),
    "release_status" TEXT NOT NULL DEFAULT ('PRE_RELEASE'),
    "current_stage" TEXT,
    "draft" INTEGER NOT NULL DEFAULT (false) CHECK ("draft" IN (0,1)),
    "tag" TEXT,
    "source_type" TEXT,
    "sources" TEXT NOT NULL DEFAULT ('[]') CHECK (("sources" IS NULL OR json_valid("sources"))),
    "signing_key_name" TEXT,
    "release_bundle_sha256" TEXT,
    "manifest" TEXT CHECK (("manifest" IS NULL OR json_valid("manifest"))),
    "created_by" TEXT NOT NULL,
    "created_by_id" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "created_millis" INTEGER NOT NULL,
    "deleted_by" TEXT,
    "deleted_at" TEXT,
    CONSTRAINT "compat_lc_bundles_created_by_id_fkey" FOREIGN KEY (created_by_id) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "compat_lc_bundles_pkey" PRIMARY KEY (id)
);

CREATE TABLE "compat_lc_event_subscriptions" (
    "key" TEXT NOT NULL,
    "domain" TEXT NOT NULL,
    "event_types" TEXT NOT NULL DEFAULT ('[]') CHECK (("event_types" IS NULL OR json_valid("event_types"))),
    "criteria" TEXT NOT NULL DEFAULT ('{}') CHECK (("criteria" IS NULL OR json_valid("criteria"))),
    "project_key" TEXT,
    "enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("enabled" IN (0,1)),
    "url" TEXT,
    "document" TEXT NOT NULL CHECK (("document" IS NULL OR json_valid("document"))),
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_lc_event_subscriptions_pkey" PRIMARY KEY (key)
);

CREATE TABLE "compat_lc_evidence" (
    "id" TEXT NOT NULL,
    "subject_repository_key" TEXT NOT NULL,
    "subject_path" TEXT NOT NULL,
    "subject_sha256" TEXT,
    "name" TEXT NOT NULL,
    "predicate_type" TEXT NOT NULL,
    "predicate" TEXT NOT NULL DEFAULT ('{}') CHECK (("predicate" IS NULL OR json_valid("predicate"))),
    "dsse" TEXT NOT NULL CHECK (("dsse" IS NULL OR json_valid("dsse"))),
    "bundle_id" TEXT,
    "selector" TEXT,
    "created_by" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_lc_evidence_bundle_id_fkey" FOREIGN KEY (bundle_id) REFERENCES compat_lc_bundles(id) ON DELETE CASCADE,
    CONSTRAINT "compat_lc_evidence_pkey" PRIMARY KEY (id)
);

CREATE TABLE "compat_lc_lifecycles" (
    "project_key" TEXT NOT NULL,
    "promote_stages" TEXT NOT NULL DEFAULT ('[]') CHECK (("promote_stages" IS NULL OR json_valid("promote_stages"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_lc_lifecycles_pkey" PRIMARY KEY (project_key)
);

CREATE TABLE "compat_lc_promoted_files" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "promotion_id" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "repository_key" TEXT NOT NULL,
    "path" TEXT NOT NULL,
    "sha256" TEXT NOT NULL,
    "artifact_id" TEXT,
    CONSTRAINT "compat_lc_promoted_files_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE SET NULL,
    CONSTRAINT "compat_lc_promoted_files_pkey" PRIMARY KEY (id),
    CONSTRAINT "compat_lc_promoted_files_promotion_id_fkey" FOREIGN KEY (promotion_id) REFERENCES compat_lc_promotions(id) ON DELETE CASCADE,
    CONSTRAINT "compat_lc_promoted_files_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_lc_promotions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "bundle_id" TEXT NOT NULL,
    "environment" TEXT NOT NULL,
    "source_environment" TEXT,
    "operation" TEXT NOT NULL DEFAULT ('copy'),
    "status" TEXT NOT NULL DEFAULT ('COMPLETED'),
    "included_repository_keys" TEXT NOT NULL DEFAULT ('[]') CHECK (("included_repository_keys" IS NULL OR json_valid("included_repository_keys"))),
    "excluded_repository_keys" TEXT NOT NULL DEFAULT ('[]') CHECK (("excluded_repository_keys" IS NULL OR json_valid("excluded_repository_keys"))),
    "created_by" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "created_millis" INTEGER NOT NULL,
    CONSTRAINT "compat_lc_promotions_bundle_id_fkey" FOREIGN KEY (bundle_id) REFERENCES compat_lc_bundles(id) ON DELETE CASCADE,
    CONSTRAINT "compat_lc_promotions_operation_check" CHECK ((operation IN ('copy', 'move'))),
    CONSTRAINT "compat_lc_promotions_pkey" PRIMARY KEY (id)
);

CREATE TABLE "compat_lc_stages" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL,
    "project_key" TEXT,
    "category" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_lc_stages_category_check" CHECK ((category IN ('promote', 'release', 'none'))),
    CONSTRAINT "compat_lc_stages_pkey" PRIMARY KEY (id)
);

CREATE TABLE "compat_lt_keypairs" (
    "pair_name" TEXT NOT NULL,
    "pair_type" TEXT NOT NULL,
    "alias" TEXT NOT NULL DEFAULT (''),
    "public_key" TEXT NOT NULL,
    "private_key_enc" BLOB NOT NULL,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_lt_keypairs_pair_type_check" CHECK ((pair_type IN ('ECDSA', 'ED25519'))),
    CONSTRAINT "compat_lt_keypairs_pkey" PRIMARY KEY (pair_name)
);

CREATE TABLE "compat_lt_mcp_servers" (
    "name" TEXT NOT NULL,
    "kind" TEXT NOT NULL,
    "project_key" TEXT NOT NULL,
    "spec" TEXT NOT NULL CHECK (("spec" IS NULL OR json_valid("spec"))),
    "created_by" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_lt_mcp_servers_kind_check" CHECK ((kind IN ('remote', 'local'))),
    CONSTRAINT "compat_lt_mcp_servers_pkey" PRIMARY KEY (name)
);

CREATE TABLE "compat_lt_npm_migrations" (
    "repository_id" TEXT NOT NULL,
    "job_id" TEXT NOT NULL,
    "status" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_lt_npm_migrations_pkey" PRIMARY KEY (repository_id),
    CONSTRAINT "compat_lt_npm_migrations_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_lt_platform_auditors" (
    "user_id" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_lt_platform_auditors_pkey" PRIMARY KEY (user_id),
    CONSTRAINT "compat_lt_platform_auditors_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "compat_lt_project_builds" (
    "project" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "number" TEXT NOT NULL,
    "started" TEXT NOT NULL,
    "body" TEXT NOT NULL CHECK (("body" IS NULL OR json_valid("body"))),
    "path" TEXT NOT NULL,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_lt_project_builds_pkey" PRIMARY KEY (project, name, number)
);

CREATE TABLE "compat_lt_property_sets" (
    "name" TEXT NOT NULL,
    "properties" TEXT NOT NULL DEFAULT ('[]') CHECK (("properties" IS NULL OR json_valid("properties"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_lt_property_sets_pkey" PRIMARY KEY (name)
);

CREATE TABLE "compat_migration_jobs" (
    "job_id" TEXT NOT NULL,
    "package_type" TEXT NOT NULL,
    "repo_key" TEXT NOT NULL,
    "repo_type" TEXT NOT NULL,
    "migration_type" TEXT NOT NULL,
    "dry_run" INTEGER NOT NULL CHECK ("dry_run" IN (0,1)),
    "status" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "finished_at" TEXT,
    CONSTRAINT "compat_migration_jobs_pkey" PRIMARY KEY (job_id)
);

CREATE TABLE "compat_permission_grants" (
    "permission_id" TEXT NOT NULL,
    CONSTRAINT "compat_permission_grants_permission_id_fkey" FOREIGN KEY (permission_id) REFERENCES permissions(id) ON DELETE CASCADE,
    CONSTRAINT "compat_permission_grants_pkey" PRIMARY KEY (permission_id)
);

CREATE TABLE "compat_permission_principals" (
    "target" TEXT NOT NULL,
    "kind" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "principal_id" TEXT NOT NULL,
    CONSTRAINT "compat_permission_principals_kind_check" CHECK ((kind IN ('user', 'group'))),
    CONSTRAINT "compat_permission_principals_pkey" PRIMARY KEY (target, kind, name),
    CONSTRAINT "compat_permission_principals_target_fkey" FOREIGN KEY (target) REFERENCES compat_permission_targets(name) ON UPDATE CASCADE ON DELETE CASCADE
);

CREATE TABLE "compat_permission_targets" (
    "name" TEXT NOT NULL,
    "document" TEXT NOT NULL CHECK (("document" IS NULL OR json_valid("document"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_permission_targets_document_check" CHECK ((json_type(document) = 'object')),
    CONSTRAINT "compat_permission_targets_pkey" PRIMARY KEY (name)
);

CREATE TABLE "compat_pf_certificates" (
    "alias" TEXT NOT NULL,
    "certificate_pem" TEXT NOT NULL,
    "key_encrypted" BLOB NOT NULL,
    "issued_to" TEXT NOT NULL,
    "issued_by" TEXT NOT NULL,
    "issued_on" TEXT NOT NULL,
    "valid_until" TEXT NOT NULL,
    "fingerprint" TEXT NOT NULL,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_pf_certificates_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "compat_pf_certificates_pkey" PRIMARY KEY (alias)
);

CREATE TABLE "compat_properties" (
    "repository_id" TEXT NOT NULL,
    "path" TEXT NOT NULL,
    "key" TEXT NOT NULL,
    "value" TEXT NOT NULL DEFAULT (''),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_properties_pkey" PRIMARY KEY (repository_id, path, key, value),
    CONSTRAINT "compat_properties_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_repo_config" (
    "repository_id" TEXT NOT NULL,
    "rclass" TEXT NOT NULL,
    "package_type" TEXT NOT NULL,
    "config" TEXT NOT NULL DEFAULT ('{}') CHECK (("config" IS NULL OR json_valid("config"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_repo_config_pkey" PRIMARY KEY (repository_id),
    CONSTRAINT "compat_repo_config_rclass_check" CHECK ((rclass IN ('local', 'remote', 'virtual', 'federated'))),
    CONSTRAINT "compat_repo_config_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_settings" (
    "key" TEXT NOT NULL,
    "document" TEXT NOT NULL CHECK (("document" IS NULL OR json_valid("document"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_settings_pkey" PRIMARY KEY (key)
);

CREATE TABLE "compat_terraform_workspaces" (
    "repository_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "locked" INTEGER NOT NULL DEFAULT (false) CHECK ("locked" IN (0,1)),
    "lock_reason" TEXT,
    "locked_by" TEXT,
    "locked_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_terraform_workspaces_pkey" PRIMARY KEY (repository_id, name),
    CONSTRAINT "compat_terraform_workspaces_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_trash_properties" (
    "artifact_id" TEXT NOT NULL,
    "key" TEXT NOT NULL,
    "value" TEXT NOT NULL DEFAULT (''),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_trash_properties_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "compat_trash_properties_pkey" PRIMARY KEY (artifact_id, key, value)
);

CREATE TABLE "compat_user_config" (
    "user_id" TEXT NOT NULL,
    "profile_updatable" INTEGER NOT NULL DEFAULT (true) CHECK ("profile_updatable" IN (0,1)),
    "disable_ui_access" INTEGER NOT NULL DEFAULT (false) CHECK ("disable_ui_access" IN (0,1)),
    "internal_password_disabled" INTEGER NOT NULL DEFAULT (false) CHECK ("internal_password_disabled" IN (0,1)),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_user_config_pkey" PRIMARY KEY (user_id),
    CONSTRAINT "compat_user_config_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "compat_wk_alerts" (
    "worker_key" TEXT NOT NULL,
    "id" TEXT NOT NULL,
    "record" TEXT NOT NULL CHECK (("record" IS NULL OR json_valid("record"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_wk_alerts_pkey" PRIMARY KEY (worker_key, id)
);

CREATE TABLE "compat_wk_executions" (
    "id" TEXT NOT NULL,
    "worker_key" TEXT NOT NULL,
    "start_ms" INTEGER NOT NULL,
    "record" TEXT NOT NULL CHECK (("record" IS NULL OR json_valid("record"))),
    CONSTRAINT "compat_wk_executions_pkey" PRIMARY KEY (id)
);

CREATE TABLE "compat_wk_workers" (
    "key" TEXT NOT NULL,
    "project_key" TEXT,
    "action" TEXT NOT NULL,
    "enabled" INTEGER NOT NULL DEFAULT (false) CHECK ("enabled" IN (0,1)),
    "definition" TEXT NOT NULL CHECK (("definition" IS NULL OR json_valid("definition"))),
    "secrets" BLOB,
    "secret_keys" TEXT NOT NULL DEFAULT ('[]') CHECK (("secret_keys" IS NULL OR json_valid("secret_keys"))),
    "state" TEXT NOT NULL DEFAULT ('{}') CHECK (("state" IS NULL OR json_valid("state"))),
    "version" INTEGER NOT NULL DEFAULT (1),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_wk_workers_pkey" PRIMARY KEY (key)
);

CREATE TABLE "compat_xr_artifacts" (
    "artifact_id" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "scanned_at" TEXT,
    "evaluated_at" TEXT,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "findings_at" TEXT,
    CONSTRAINT "compat_xr_artifacts_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "compat_xr_artifacts_pkey" PRIMARY KEY (artifact_id),
    CONSTRAINT "compat_xr_artifacts_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_xr_audit_log" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "event_name" TEXT NOT NULL,
    "event_subject" TEXT NOT NULL,
    "event_details" TEXT NOT NULL DEFAULT ('{}') CHECK (("event_details" IS NULL OR json_valid("event_details"))),
    "occurred_at" TEXT NOT NULL DEFAULT (clock_time()),
    "triggered_by" TEXT NOT NULL,
    "correlation_id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    CONSTRAINT "compat_xr_audit_log_pkey" PRIMARY KEY (id)
);

CREATE TABLE "compat_xr_component_issues" (
    "component_id" TEXT NOT NULL,
    "issue_id" TEXT NOT NULL,
    "first_seen" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_component_issues_issue_id_fkey" FOREIGN KEY (issue_id) REFERENCES compat_xr_issues(issue_id) ON DELETE CASCADE,
    CONSTRAINT "compat_xr_component_issues_pkey" PRIMARY KEY (component_id, issue_id)
);

CREATE TABLE "compat_xr_component_licenses" (
    "component_id" TEXT NOT NULL,
    "licenses" TEXT NOT NULL DEFAULT ('[]') CHECK (("licenses" IS NULL OR json_valid("licenses"))),
    "fetched_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_component_licenses_pkey" PRIMARY KEY (component_id)
);

CREATE TABLE "compat_xr_components" (
    "artifact_id" TEXT NOT NULL,
    "component_id" TEXT NOT NULL,
    "short_id" TEXT NOT NULL,
    "purl" TEXT NOT NULL,
    "pkg_type" TEXT NOT NULL,
    "licenses" TEXT NOT NULL DEFAULT ('[]') CHECK (("licenses" IS NULL OR json_valid("licenses"))),
    "is_root" INTEGER NOT NULL DEFAULT (false) CHECK ("is_root" IN (0,1)),
    "path" TEXT,
    CONSTRAINT "compat_xr_components_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "compat_xr_components_pkey" PRIMARY KEY (artifact_id, component_id)
);

CREATE TABLE "compat_xr_copyrights" (
    "component_id" TEXT NOT NULL,
    "copyrights" TEXT NOT NULL DEFAULT ('[]') CHECK (("copyrights" IS NULL OR json_valid("copyrights"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_copyrights_pkey" PRIMARY KEY (component_id)
);

CREATE TABLE "compat_xr_findings" (
    "artifact_id" TEXT NOT NULL,
    "issue_id" TEXT NOT NULL,
    "component_id" TEXT NOT NULL,
    "severity" TEXT NOT NULL,
    "fixed_versions" TEXT NOT NULL DEFAULT ('[]') CHECK (("fixed_versions" IS NULL OR json_valid("fixed_versions"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_findings_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "compat_xr_findings_issue_id_fkey" FOREIGN KEY (issue_id) REFERENCES compat_xr_issues(issue_id) ON DELETE CASCADE,
    CONSTRAINT "compat_xr_findings_pkey" PRIMARY KEY (artifact_id, issue_id, component_id)
);

CREATE TABLE "compat_xr_graph_scans" (
    "id" TEXT NOT NULL,
    "root" TEXT NOT NULL,
    "request" TEXT NOT NULL CHECK (("request" IS NULL OR json_valid("request"))),
    "watches" TEXT NOT NULL DEFAULT ('[]') CHECK (("watches" IS NULL OR json_valid("watches"))),
    "repo_path" TEXT,
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "outcome" TEXT CHECK (("outcome" IS NULL OR json_valid("outcome"))),
    "error" TEXT,
    "created_by" TEXT NOT NULL DEFAULT (''),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_graph_scans_pkey" PRIMARY KEY (id)
);

CREATE TABLE "compat_xr_ignore_rules" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "author" TEXT NOT NULL,
    "notes" TEXT NOT NULL,
    "filters" TEXT NOT NULL CHECK (("filters" IS NULL OR json_valid("filters"))),
    "expires_at" TEXT,
    "expires_raw" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "deleted_by" TEXT,
    "deleted_at" TEXT,
    CONSTRAINT "compat_xr_ignore_rules_pkey" PRIMARY KEY (id)
);

CREATE TABLE "compat_xr_index_builds" (
    "name" TEXT NOT NULL,
    "added_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_index_builds_pkey" PRIMARY KEY (name)
);

CREATE TABLE "compat_xr_index_patterns" (
    "kind" TEXT NOT NULL,
    "include_patterns" TEXT NOT NULL DEFAULT ('[]') CHECK (("include_patterns" IS NULL OR json_valid("include_patterns"))),
    "exclude_patterns" TEXT NOT NULL DEFAULT ('[]') CHECK (("exclude_patterns" IS NULL OR json_valid("exclude_patterns"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_index_patterns_pkey" PRIMARY KEY (kind)
);

CREATE TABLE "compat_xr_index_rbv2" (
    "repository_key" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "added_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_index_rbv2_pkey" PRIMARY KEY (repository_key, name)
);

CREATE TABLE "compat_xr_issues" (
    "issue_id" TEXT NOT NULL DEFAULT ('XRAY-' || gen_random_uuid()),
    "issue_key" TEXT NOT NULL,
    "osv_id" TEXT,
    "aliases" TEXT NOT NULL DEFAULT ('[]') CHECK (("aliases" IS NULL OR json_valid("aliases"))),
    "provider" TEXT NOT NULL,
    "issue_type" TEXT NOT NULL DEFAULT ('security'),
    "severity" TEXT NOT NULL,
    "summary" TEXT NOT NULL DEFAULT (''),
    "source_summary" INTEGER NOT NULL DEFAULT (false) CHECK ("source_summary" IN (0,1)),
    "description" TEXT NOT NULL DEFAULT (''),
    "cvss_v2_vector" TEXT,
    "cvss_v2_score" REAL,
    "cvss_v3_vector" TEXT,
    "cvss_v3_score" REAL,
    "cvss_v4_vector" TEXT,
    "cwe" TEXT NOT NULL DEFAULT ('[]') CHECK (("cwe" IS NULL OR json_valid("cwe"))),
    "published" TEXT,
    "refs" TEXT NOT NULL DEFAULT ('[]') CHECK (("refs" IS NULL OR json_valid("refs"))),
    "osv_affected" TEXT CHECK (("osv_affected" IS NULL OR json_valid("osv_affected"))),
    "osv_at" TEXT,
    "osv_tries" INTEGER NOT NULL DEFAULT (0),
    "nvd_at" TEXT,
    "nvd_tries" INTEGER NOT NULL DEFAULT (0),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "custom" TEXT CHECK (("custom" IS NULL OR json_valid("custom"))),
    CONSTRAINT "compat_xr_issues_issue_key_key" UNIQUE (issue_key),
    CONSTRAINT "compat_xr_issues_pkey" PRIMARY KEY (issue_id)
);

CREATE TABLE "compat_xr_license_overrides" (
    "component_id" TEXT NOT NULL,
    "license" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_license_overrides_pkey" PRIMARY KEY (component_id, license)
);

CREATE TABLE "compat_xr_license_priorities" (
    "name" TEXT NOT NULL,
    "priority" INTEGER NOT NULL,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_license_priorities_pkey" PRIMARY KEY (name)
);

CREATE TABLE "compat_xr_licenses_custom" (
    "name" TEXT NOT NULL,
    "full_name" TEXT NOT NULL DEFAULT (''),
    "refs" TEXT NOT NULL DEFAULT ('[]') CHECK (("refs" IS NULL OR json_valid("refs"))),
    "category" TEXT NOT NULL DEFAULT ('Uncategorized'),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_licenses_custom_pkey" PRIMARY KEY (name)
);

CREATE TABLE "compat_xr_pkg_meta" (
    "pkg_type" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "doc" TEXT CHECK (("doc" IS NULL OR json_valid("doc"))),
    "fetched_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_pkg_meta_pkey" PRIMARY KEY (pkg_type, name)
);

CREATE TABLE "compat_xr_policies" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL,
    "project_key" TEXT,
    "type" TEXT NOT NULL,
    "description" TEXT,
    "rules" TEXT NOT NULL DEFAULT ('[]') CHECK (("rules" IS NULL OR json_valid("rules"))),
    "author" TEXT NOT NULL,
    "created_at" TEXT NOT NULL,
    "modified_at" TEXT NOT NULL,
    CONSTRAINT "compat_xr_policies_name_key" UNIQUE (name),
    CONSTRAINT "compat_xr_policies_pkey" PRIMARY KEY (id),
    CONSTRAINT "compat_xr_policies_type_check" CHECK ((type IN ('security', 'license', 'operational_risk')))
);

CREATE TABLE "compat_xr_reports" (
    "id" INTEGER PRIMARY KEY AUTOINCREMENT,
    "kind" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "request" TEXT NOT NULL CHECK (("request" IS NULL OR json_valid("request"))),
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "total_artifacts" INTEGER NOT NULL DEFAULT (0),
    "processed_artifacts" INTEGER NOT NULL DEFAULT (0),
    "rows" TEXT NOT NULL DEFAULT ('[]') CHECK (("rows" IS NULL OR json_valid("rows"))),
    "author" TEXT NOT NULL,
    "aborting_user" TEXT,
    "error" TEXT,
    "start_time" TEXT NOT NULL DEFAULT (clock_time()),
    "end_time" TEXT,
    CONSTRAINT "compat_xr_reports_kind_check" CHECK ((kind IN ('vulnerabilities', 'licenses', 'operationalRisks', 'violations', 'cveSearch')))
);

CREATE TABLE "compat_xr_repos_config" (
    "repository_id" TEXT NOT NULL,
    "config" TEXT NOT NULL CHECK (("config" IS NULL OR json_valid("config"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_repos_config_pkey" PRIMARY KEY (repository_id),
    CONSTRAINT "compat_xr_repos_config_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "compat_xr_settings" (
    "name" TEXT NOT NULL,
    "value" TEXT NOT NULL CHECK (("value" IS NULL OR json_valid("value"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_settings_pkey" PRIMARY KEY (name)
);

CREATE TABLE "compat_xr_state" (
    "worker" TEXT NOT NULL,
    "watermark_at" TEXT NOT NULL DEFAULT ('1970-01-01 01:00:00+01'),
    "watermark_id" TEXT NOT NULL DEFAULT ('00000000-0000-0000-0000-000000000000'),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_state_pkey" PRIMARY KEY (worker)
);

CREATE TABLE "compat_xr_violations" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "watch_id" TEXT NOT NULL,
    "policy_id" TEXT NOT NULL,
    "rule_name" TEXT NOT NULL,
    "kind" TEXT NOT NULL,
    "issue_id" TEXT NOT NULL,
    "artifact_id" TEXT NOT NULL,
    "components" TEXT NOT NULL DEFAULT ('[]') CHECK (("components" IS NULL OR json_valid("components"))),
    "severity" TEXT NOT NULL,
    "is_blocking" INTEGER NOT NULL DEFAULT (false) CHECK ("is_blocking" IN (0,1)),
    "fail_build" INTEGER NOT NULL DEFAULT (false) CHECK ("fail_build" IN (0,1)),
    "ignore_rule_id" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_violations_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "compat_xr_violations_kind_check" CHECK ((kind IN ('security', 'license', 'operational_risk'))),
    CONSTRAINT "compat_xr_violations_pkey" PRIMARY KEY (id),
    CONSTRAINT "compat_xr_violations_policy_id_fkey" FOREIGN KEY (policy_id) REFERENCES compat_xr_policies(id) ON DELETE CASCADE,
    CONSTRAINT "compat_xr_violations_watch_id_fkey" FOREIGN KEY (watch_id) REFERENCES compat_xr_watches(id) ON DELETE CASCADE,
    CONSTRAINT "compat_xr_violations_watch_id_policy_id_rule_name_issue_id__key" UNIQUE (watch_id, policy_id, rule_name, issue_id, artifact_id)
);

CREATE TABLE "compat_xr_watch_policies" (
    "watch_id" TEXT NOT NULL,
    "policy_id" TEXT NOT NULL,
    "position" INTEGER NOT NULL DEFAULT (0),
    CONSTRAINT "compat_xr_watch_policies_pkey" PRIMARY KEY (watch_id, policy_id),
    CONSTRAINT "compat_xr_watch_policies_policy_id_fkey" FOREIGN KEY (policy_id) REFERENCES compat_xr_policies(id) ON DELETE RESTRICT,
    CONSTRAINT "compat_xr_watch_policies_watch_id_fkey" FOREIGN KEY (watch_id) REFERENCES compat_xr_watches(id) ON DELETE CASCADE
);

CREATE TABLE "compat_xr_watches" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL,
    "project_key" TEXT,
    "description" TEXT,
    "active" INTEGER NOT NULL DEFAULT (false) CHECK ("active" IN (0,1)),
    "resources" TEXT NOT NULL DEFAULT ('[]') CHECK (("resources" IS NULL OR json_valid("resources"))),
    "doc" TEXT NOT NULL DEFAULT ('{}') CHECK (("doc" IS NULL OR json_valid("doc"))),
    "created_by" TEXT NOT NULL DEFAULT (''),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "modified_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_watches_name_key" UNIQUE (name),
    CONSTRAINT "compat_xr_watches_pkey" PRIMARY KEY (id)
);

CREATE TABLE "compat_xr_webhooks" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL,
    "url" TEXT NOT NULL,
    "description" TEXT,
    "headers" TEXT CHECK (("headers" IS NULL OR json_valid("headers"))),
    "user_name" TEXT,
    "password_encrypted" BLOB,
    "use_proxy" INTEGER NOT NULL DEFAULT (false) CHECK ("use_proxy" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "modified_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "compat_xr_webhooks_name_key" UNIQUE (name),
    CONSTRAINT "compat_xr_webhooks_pkey" PRIMARY KEY (id),
    CONSTRAINT "compat_xr_webhooks_url_key" UNIQUE (url)
);

CREATE TABLE "conda_channel_state" (
    "repository_id" TEXT NOT NULL,
    "backfill_cursor" TEXT,
    "backfill_done_at" TEXT,
    "next_hold_expiry" TEXT,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "conda_channel_state_pkey" PRIMARY KEY (repository_id),
    CONSTRAINT "conda_channel_state_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "conda_repodata_jlap" (
    "repository_id" TEXT NOT NULL,
    "subdir" TEXT NOT NULL,
    "jlap" BLOB,
    "latest_revision" INTEGER,
    "latest_hash" BLOB,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "conda_repodata_jlap_pkey" PRIMARY KEY (repository_id, subdir),
    CONSTRAINT "conda_repodata_jlap_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "conda_repodata_patch_generations" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "subdir" TEXT NOT NULL,
    "generation" TEXT NOT NULL,
    "first_seen_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "conda_repodata_patch_generations_pkey" PRIMARY KEY (id),
    CONSTRAINT "conda_repodata_patch_generations_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "conda_repodata_patch_generations_unique" UNIQUE (repository_id, subdir, generation)
);

CREATE TABLE "conda_repodata_revisions" (
    "id" INTEGER NOT NULL,
    "repository_id" TEXT NOT NULL,
    "subdir" TEXT NOT NULL,
    "revision" INTEGER NOT NULL,
    "blake2b" BLOB NOT NULL,
    "document" BLOB NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "conda_repodata_revisions_pkey" PRIMARY KEY (id),
    CONSTRAINT "conda_repodata_revisions_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "conda_shard_dirty" (
    "repository_id" TEXT NOT NULL,
    "subdir" TEXT NOT NULL,
    "package_name" TEXT NOT NULL,
    "mark" INTEGER NOT NULL,
    "marked_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "conda_shard_dirty_pkey" PRIMARY KEY (repository_id, subdir, package_name, mark),
    CONSTRAINT "conda_shard_dirty_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "conda_shard_index" (
    "repository_id" TEXT NOT NULL,
    "subdir" TEXT NOT NULL,
    "package_name" TEXT NOT NULL,
    "shard_hash" BLOB,
    "shard" BLOB,
    "origin" TEXT NOT NULL DEFAULT ('hosted'),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "conda_shard_index_check" CHECK (((shard_hash IS NULL) = (shard IS NULL))),
    CONSTRAINT "conda_shard_index_origin_check" CHECK ((origin IN ('hosted', 'synthesized'))),
    CONSTRAINT "conda_shard_index_pkey" PRIMARY KEY (repository_id, subdir, package_name),
    CONSTRAINT "conda_shard_index_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "conda_subdir_revisions" (
    "repository_id" TEXT NOT NULL,
    "subdir" TEXT NOT NULL,
    "revision" INTEGER NOT NULL DEFAULT (0),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "conda_subdir_revisions_pkey" PRIMARY KEY (repository_id, subdir),
    CONSTRAINT "conda_subdir_revisions_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "conda_synthesized_subdirs" (
    "repository_id" TEXT NOT NULL,
    "subdir" TEXT NOT NULL,
    "source_path" TEXT,
    "source_sha256" TEXT,
    "built_at" TEXT,
    "stale_since" TEXT,
    "checked_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "conda_synthesized_subdirs_pkey" PRIMARY KEY (repository_id, subdir),
    CONSTRAINT "conda_synthesized_subdirs_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "crash_reports" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "error_type" TEXT NOT NULL,
    "error_message" TEXT NOT NULL,
    "stack_trace" TEXT,
    "component" TEXT NOT NULL,
    "severity" TEXT NOT NULL DEFAULT ('error'),
    "app_version" TEXT NOT NULL,
    "os_info" TEXT,
    "uptime_seconds" INTEGER,
    "context" TEXT DEFAULT ('{}') CHECK (("context" IS NULL OR json_valid("context"))),
    "submitted" INTEGER NOT NULL DEFAULT (false) CHECK ("submitted" IN (0,1)),
    "submitted_at" TEXT,
    "submission_error" TEXT,
    "error_signature" TEXT NOT NULL,
    "occurrence_count" INTEGER NOT NULL DEFAULT (1),
    "first_seen_at" TEXT NOT NULL DEFAULT (clock_time()),
    "last_seen_at" TEXT NOT NULL DEFAULT (clock_time()),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "crash_reports_pkey" PRIMARY KEY (id),
    CONSTRAINT "crash_reports_severity_check" CHECK ((severity IN ('warning', 'error', 'critical', 'panic')))
);

CREATE TABLE "curation_packages" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "staging_repo_id" TEXT NOT NULL,
    "remote_repo_id" TEXT NOT NULL,
    "format" TEXT NOT NULL,
    "package_name" TEXT NOT NULL,
    "version" TEXT NOT NULL,
    "release" TEXT,
    "architecture" TEXT,
    "checksum_sha256" TEXT,
    "upstream_path" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "evaluated_at" TEXT,
    "evaluated_by" TEXT,
    "evaluation_reason" TEXT,
    "rule_id" TEXT,
    "metadata" TEXT NOT NULL DEFAULT ('{}') CHECK (("metadata" IS NULL OR json_valid("metadata"))),
    "first_seen_at" TEXT NOT NULL DEFAULT (clock_time()),
    "upstream_updated_at" TEXT,
    "primary_metadata" TEXT CHECK (("primary_metadata" IS NULL OR json_valid("primary_metadata"))),
    "attestation_state" TEXT NOT NULL DEFAULT ('unverified'),
    "attestation_identity" TEXT,
    "attestation_issuer" TEXT,
    "attestation_owner" TEXT,
    "attestation_verified_at" TEXT,
    "attestation_error" TEXT,
    CONSTRAINT "curation_packages_attestation_state_check" CHECK ((attestation_state IN ('unverified', 'verified', 'failed'))),
    CONSTRAINT "curation_packages_evaluated_by_fkey" FOREIGN KEY (evaluated_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "curation_packages_pkey" PRIMARY KEY (id),
    CONSTRAINT "curation_packages_remote_repo_id_fkey" FOREIGN KEY (remote_repo_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "curation_packages_rule_id_fkey" FOREIGN KEY (rule_id) REFERENCES curation_rules(id) ON DELETE SET NULL,
    CONSTRAINT "curation_packages_staging_repo_id_fkey" FOREIGN KEY (staging_repo_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "curation_packages_status_check" CHECK ((status IN ('pending', 'approved', 'blocked', 'review')))
);

CREATE TABLE "curation_rules" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "staging_repo_id" TEXT,
    "package_pattern" TEXT NOT NULL,
    "version_constraint" TEXT NOT NULL DEFAULT ('*'),
    "architecture" TEXT NOT NULL DEFAULT ('*'),
    "action" TEXT NOT NULL,
    "priority" INTEGER NOT NULL DEFAULT (100),
    "reason" TEXT NOT NULL,
    "enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("enabled" IN (0,1)),
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "rule_type" TEXT NOT NULL DEFAULT ('pattern'),
    "config" TEXT NOT NULL DEFAULT ('{}') CHECK (("config" IS NULL OR json_valid("config"))),
    "scope" TEXT NOT NULL DEFAULT ('repository'),
    CONSTRAINT "curation_rules_action_check" CHECK ((action IN ('allow', 'block'))),
    CONSTRAINT "curation_rules_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "curation_rules_pkey" PRIMARY KEY (id),
    CONSTRAINT "curation_rules_staging_repo_id_fkey" FOREIGN KEY (staging_repo_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "cve_history" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "sbom_id" TEXT,
    "component_id" TEXT,
    "scan_result_id" TEXT,
    "cve_id" TEXT NOT NULL CHECK (length("cve_id") <= 30),
    "affected_component" TEXT CHECK (length("affected_component") <= 500),
    "affected_version" TEXT CHECK (length("affected_version") <= 200),
    "fixed_version" TEXT CHECK (length("fixed_version") <= 200),
    "severity" TEXT CHECK (length("severity") <= 20),
    "cvss_score" REAL,
    "cve_published_at" TEXT,
    "first_detected_at" TEXT NOT NULL DEFAULT (clock_time()),
    "last_detected_at" TEXT NOT NULL DEFAULT (clock_time()),
    "status" TEXT NOT NULL DEFAULT ('open') CHECK (length("status") <= 20),
    "acknowledged_by" TEXT,
    "acknowledged_at" TEXT,
    "acknowledged_reason" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "cve_history_acknowledged_by_fkey" FOREIGN KEY (acknowledged_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "cve_history_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "cve_history_component_id_fkey" FOREIGN KEY (component_id) REFERENCES sbom_components(id) ON DELETE SET NULL,
    CONSTRAINT "cve_history_pkey" PRIMARY KEY (id),
    CONSTRAINT "cve_history_sbom_id_fkey" FOREIGN KEY (sbom_id) REFERENCES sbom_documents(id) ON DELETE SET NULL,
    CONSTRAINT "cve_history_scan_result_id_fkey" FOREIGN KEY (scan_result_id) REFERENCES scan_results(id) ON DELETE SET NULL,
    CONSTRAINT "cve_history_status_check" CHECK (((status) IN ('open', 'fixed', 'acknowledged', 'false_positive')))
);

CREATE TABLE "device_sessions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "device_code_hash" TEXT NOT NULL,
    "user_code_hash" TEXT NOT NULL,
    "client_id" TEXT NOT NULL,
    "requester_ip" TEXT,
    "requested_scopes" TEXT NOT NULL CHECK (("requested_scopes" IS NULL OR json_valid("requested_scopes"))),
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "decided_by_user_id" TEXT,
    "granted_scopes" TEXT CHECK (("granted_scopes" IS NULL OR json_valid("granted_scopes"))),
    "approver_iat" TEXT,
    "interval_secs" INTEGER NOT NULL,
    "expires_at" TEXT NOT NULL,
    "last_polled_at" TEXT,
    "poll_count" INTEGER NOT NULL DEFAULT (0),
    "decided_at" TEXT,
    "consumed_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "device_sessions_client_id_check" CHECK (((length(client_id) >= 1) AND (length(client_id) <= 128))),
    CONSTRAINT "device_sessions_consumed_at" CHECK (((status = 'consumed') = (consumed_at IS NOT NULL))),
    CONSTRAINT "device_sessions_decided_by_user_id_fkey" FOREIGN KEY (decided_by_user_id) REFERENCES users(id) ON DELETE CASCADE,
    CONSTRAINT "device_sessions_decision_recorded" CHECK (((status = 'pending') OR ((decided_by_user_id IS NOT NULL) AND (decided_at IS NOT NULL)))),
    CONSTRAINT "device_sessions_device_code_hash_key" UNIQUE (device_code_hash),
    CONSTRAINT "device_sessions_grant_recorded" CHECK (
CASE
    WHEN (status IN ('approved', 'consumed')) THEN ((granted_scopes IS NOT NULL) AND (approver_iat IS NOT NULL))
    ELSE ((granted_scopes IS NULL) AND (approver_iat IS NULL))
END),
    CONSTRAINT "device_sessions_interval_secs_check" CHECK (((interval_secs >= 1) AND (interval_secs <= 300))),
    CONSTRAINT "device_sessions_pkey" PRIMARY KEY (id),
    CONSTRAINT "device_sessions_requester_ip_check" CHECK (((requester_ip IS NULL) OR (length(requester_ip) <= 64))),
    CONSTRAINT "device_sessions_status_check" CHECK ((status IN ('pending', 'approved', 'denied', 'consumed'))),
    CONSTRAINT "device_sessions_user_code_hash_key" UNIQUE (user_code_hash)
);

CREATE TABLE "distribution_edge_nodes" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL,
    "display_name" TEXT NOT NULL,
    "url" TEXT NOT NULL,
    "region" TEXT NOT NULL DEFAULT ('eu-west'),
    "zone" TEXT NOT NULL DEFAULT ('default'),
    "auth_type" TEXT NOT NULL DEFAULT ('bearer'),
    "api_key_ref" TEXT NOT NULL DEFAULT (''),
    "status" TEXT NOT NULL DEFAULT ('unknown'),
    "last_heartbeat_at" TEXT,
    "last_error" TEXT,
    "capabilities" TEXT NOT NULL DEFAULT ('{}') CHECK (("capabilities" IS NULL OR json_valid("capabilities"))),
    "labels" TEXT NOT NULL DEFAULT ('{}') CHECK (("labels" IS NULL OR json_valid("labels"))),
    "created_by" TEXT NOT NULL DEFAULT ('system'),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "distribution_edge_nodes_name_key" UNIQUE (name),
    CONSTRAINT "distribution_edge_nodes_pkey" PRIMARY KEY (id)
);

CREATE TABLE "distribution_job_targets" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "job_id" TEXT NOT NULL,
    "edge_node_id" TEXT NOT NULL,
    "edge_node_name" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "artifact_count" INTEGER NOT NULL DEFAULT (0),
    "transferred_bytes" INTEGER NOT NULL DEFAULT (0),
    "message" TEXT NOT NULL DEFAULT (''),
    "started_at" TEXT,
    "completed_at" TEXT,
    CONSTRAINT "distribution_job_targets_edge_node_id_fkey" FOREIGN KEY (edge_node_id) REFERENCES distribution_edge_nodes(id) ON DELETE CASCADE,
    CONSTRAINT "distribution_job_targets_job_id_fkey" FOREIGN KEY (job_id) REFERENCES distribution_jobs(id) ON DELETE CASCADE,
    CONSTRAINT "distribution_job_targets_pkey" PRIMARY KEY (id)
);

CREATE TABLE "distribution_jobs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "release_bundle_name" TEXT NOT NULL,
    "release_bundle_version" TEXT NOT NULL,
    "operation" TEXT NOT NULL DEFAULT ('distribute'),
    "dry_run" INTEGER NOT NULL DEFAULT (false) CHECK ("dry_run" IN (0,1)),
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "target_summary" TEXT NOT NULL DEFAULT ('{}') CHECK (("target_summary" IS NULL OR json_valid("target_summary"))),
    "initiated_by" TEXT NOT NULL DEFAULT ('system'),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "completed_at" TEXT,
    CONSTRAINT "distribution_jobs_pkey" PRIMARY KEY (id)
);

CREATE TABLE "download_statistics" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "user_id" TEXT,
    "ip_address" TEXT CHECK (length("ip_address") <= 45),
    "user_agent" TEXT CHECK (length("user_agent") <= 512),
    "downloaded_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "download_statistics_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "download_statistics_pkey" PRIMARY KEY (id),
    CONSTRAINT "download_statistics_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE SET NULL
);

CREATE TABLE "download_tickets" (
    "ticket" TEXT NOT NULL CHECK (length("ticket") <= 64),
    "user_id" TEXT NOT NULL,
    "purpose" TEXT NOT NULL CHECK (length("purpose") <= 50),
    "resource_path" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "expires_at" TEXT NOT NULL DEFAULT (datetime_utc('+00:00:30')),
    "scope_recorded" INTEGER NOT NULL DEFAULT (false) CHECK ("scope_recorded" IN (0,1)),
    "allowed_repo_ids" TEXT CHECK (("allowed_repo_ids" IS NULL OR json_valid("allowed_repo_ids"))),
    CONSTRAINT "download_tickets_pkey" PRIMARY KEY (ticket),
    CONSTRAINT "download_tickets_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "email_subscriptions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT,
    "recipients" TEXT NOT NULL CHECK (("recipients" IS NULL OR json_valid("recipients"))),
    "event_types" TEXT NOT NULL DEFAULT ('[]') CHECK (("event_types" IS NULL OR json_valid("event_types"))),
    "enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("enabled" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "email_subscriptions_pkey" PRIMARY KEY (id),
    CONSTRAINT "email_subscriptions_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "environment_advisory_state" (
    "environment_id" TEXT NOT NULL,
    "advisory_id" TEXT NOT NULL,
    "ecosystem" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "version" TEXT NOT NULL,
    "summary" TEXT,
    "severity" TEXT,
    "fixed_version" TEXT,
    "source_url" TEXT,
    "affected_since" TEXT NOT NULL DEFAULT (clock_time()),
    "last_evaluated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "environment_advisory_state_environment_id_fkey" FOREIGN KEY (environment_id) REFERENCES environments(id) ON DELETE CASCADE,
    CONSTRAINT "environment_advisory_state_pkey" PRIMARY KEY (environment_id, advisory_id, ecosystem, name, version)
);

CREATE TABLE "environment_advisory_transitions" (
    "id" INTEGER NOT NULL,
    "environment_id" TEXT NOT NULL,
    "advisory_id" TEXT NOT NULL,
    "ecosystem" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "version" TEXT NOT NULL,
    "kind" TEXT NOT NULL,
    "summary" TEXT,
    "severity" TEXT,
    "fixed_version" TEXT,
    "source_url" TEXT,
    "detected_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "environment_advisory_transitions_environment_id_fkey" FOREIGN KEY (environment_id) REFERENCES environments(id) ON DELETE CASCADE,
    CONSTRAINT "environment_advisory_transitions_kind_check" CHECK ((kind IN ('new-affected', 'no-longer-affected'))),
    CONSTRAINT "environment_advisory_transitions_pkey" PRIMARY KEY (id)
);

CREATE TABLE "environment_edges" (
    "id" INTEGER NOT NULL,
    "environment_id" TEXT NOT NULL,
    "scope_environment" TEXT,
    "scope_platform" TEXT,
    "from_key" TEXT NOT NULL,
    "to_key" TEXT NOT NULL,
    "kind" TEXT NOT NULL,
    "requirement" TEXT NOT NULL DEFAULT (''),
    CONSTRAINT "environment_edges_environment_id_fkey" FOREIGN KEY (environment_id) REFERENCES environments(id) ON DELETE CASCADE,
    CONSTRAINT "environment_edges_pkey" PRIMARY KEY (id)
);

CREATE TABLE "environment_packages" (
    "id" INTEGER NOT NULL,
    "environment_id" TEXT NOT NULL,
    "scope_environment" TEXT,
    "scope_platform" TEXT,
    "ecosystem" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "version" TEXT,
    "purl" TEXT,
    "purl_base" TEXT,
    "package_key" TEXT NOT NULL,
    "is_root" INTEGER NOT NULL DEFAULT (false) CHECK ("is_root" IN (0,1)),
    CONSTRAINT "environment_packages_environment_id_fkey" FOREIGN KEY (environment_id) REFERENCES environments(id) ON DELETE CASCADE,
    CONSTRAINT "environment_packages_pkey" PRIMARY KEY (id)
);

CREATE TABLE "environments" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "lockfile_format" TEXT NOT NULL,
    "content_sha256" TEXT NOT NULL,
    "summary" TEXT NOT NULL DEFAULT ('{}') CHECK (("summary" IS NULL OR json_valid("summary"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "environments_pkey" PRIMARY KEY (id),
    CONSTRAINT "environments_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "environments_repository_id_name_key" UNIQUE (repository_id, name)
);

CREATE TABLE "finding_acknowledgements" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "lineage_id" TEXT NOT NULL,
    "repository_id" TEXT,
    "checksum_sha256" TEXT NOT NULL CHECK (length("checksum_sha256") <= 64),
    "finding_class" TEXT NOT NULL,
    "advisory_key" TEXT NOT NULL,
    "component_key" TEXT NOT NULL,
    "component_version_key" TEXT NOT NULL,
    "max_severity_rank" INTEGER NOT NULL,
    "reason" TEXT,
    "acknowledged_by" TEXT,
    "acknowledged_at" TEXT NOT NULL DEFAULT (clock_time()),
    "expires_at" TEXT,
    "expiry_recorded_at" TEXT,
    "created_via" TEXT NOT NULL,
    "carried_by" TEXT,
    "revoked_at" TEXT,
    "revoked_by" TEXT,
    "revoked_reason" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "finding_acknowledgements_acknowledged_by_fkey" FOREIGN KEY (acknowledged_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "finding_acknowledgements_carried_by_fkey" FOREIGN KEY (carried_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "finding_acknowledgements_created_via_check" CHECK ((created_via IN ('api', 'promotion', 'migration'))),
    CONSTRAINT "finding_acknowledgements_pkey" PRIMARY KEY (id),
    CONSTRAINT "finding_acknowledgements_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "finding_acknowledgements_revoked_by_fkey" FOREIGN KEY (revoked_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "finding_acknowledgements_revoked_reason_check" CHECK (((revoked_reason IS NULL) OR (revoked_reason IN ('revoked', 'superseded'))))
);

CREATE TABLE "format_handlers" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "format_key" TEXT NOT NULL CHECK (length("format_key") <= 50),
    "plugin_id" TEXT,
    "handler_type" TEXT NOT NULL CHECK ("handler_type" IN ('core','wasm')),
    "display_name" TEXT NOT NULL CHECK (length("display_name") <= 200),
    "description" TEXT,
    "extensions" TEXT NOT NULL DEFAULT ('[]') CHECK (("extensions" IS NULL OR json_valid("extensions"))),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "priority" INTEGER NOT NULL DEFAULT (0),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "format_handlers_format_key_key" UNIQUE (format_key),
    CONSTRAINT "format_handlers_pkey" PRIMARY KEY (id),
    CONSTRAINT "format_handlers_plugin_id_fkey" FOREIGN KEY (plugin_id) REFERENCES plugins(id) ON DELETE SET NULL
);

CREATE TABLE "generic_upload_staging" (
    "storage_key" TEXT NOT NULL,
    "storage_backend" TEXT NOT NULL,
    "storage_path" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "generic_upload_staging_pkey" PRIMARY KEY (storage_key)
);

CREATE TABLE "governance_activity_log" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "application_id" TEXT,
    "actor" TEXT NOT NULL,
    "action" TEXT NOT NULL,
    "resource_type" TEXT NOT NULL,
    "resource_id" TEXT NOT NULL,
    "details" TEXT NOT NULL DEFAULT ('{}') CHECK (("details" IS NULL OR json_valid("details"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "governance_activity_log_application_id_fkey" FOREIGN KEY (application_id) REFERENCES governance_applications(id) ON DELETE SET NULL,
    CONSTRAINT "governance_activity_log_pkey" PRIMARY KEY (id)
);

CREATE TABLE "governance_applications" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "key" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "description" TEXT NOT NULL DEFAULT (''),
    "project_key" TEXT NOT NULL DEFAULT ('default'),
    "criticality" TEXT NOT NULL DEFAULT ('medium'),
    "owner" TEXT NOT NULL DEFAULT (''),
    "labels" TEXT NOT NULL DEFAULT ('{}') CHECK (("labels" IS NULL OR json_valid("labels"))),
    "created_by" TEXT NOT NULL DEFAULT ('system'),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "governance_applications_key_key" UNIQUE (key),
    CONSTRAINT "governance_applications_pkey" PRIMARY KEY (id)
);

CREATE TABLE "governance_evaluations" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "application_id" TEXT NOT NULL,
    "release_bundle_name" TEXT NOT NULL DEFAULT (''),
    "release_bundle_version" TEXT NOT NULL DEFAULT (''),
    "stage" TEXT NOT NULL DEFAULT ('prod'),
    "status" TEXT NOT NULL DEFAULT ('passed'),
    "summary" TEXT NOT NULL DEFAULT ('{}') CHECK (("summary" IS NULL OR json_valid("summary"))),
    "verdicts" TEXT NOT NULL DEFAULT ('[]') CHECK (("verdicts" IS NULL OR json_valid("verdicts"))),
    "evaluated_by" TEXT NOT NULL DEFAULT ('system'),
    "evaluated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "governance_evaluations_application_id_fkey" FOREIGN KEY (application_id) REFERENCES governance_applications(id) ON DELETE CASCADE,
    CONSTRAINT "governance_evaluations_pkey" PRIMARY KEY (id)
);

CREATE TABLE "governance_policies" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "key" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "description" TEXT NOT NULL DEFAULT (''),
    "policy_type" TEXT NOT NULL DEFAULT ('security'),
    "enforcement" TEXT NOT NULL DEFAULT ('enforce'),
    "rules" TEXT NOT NULL DEFAULT ('[]') CHECK (("rules" IS NULL OR json_valid("rules"))),
    "rego_source" TEXT NOT NULL DEFAULT (''),
    "stage_scope" TEXT NOT NULL DEFAULT ('[]') CHECK (("stage_scope" IS NULL OR json_valid("stage_scope"))),
    "enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("enabled" IN (0,1)),
    "created_by" TEXT NOT NULL DEFAULT ('system'),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "governance_policies_key_key" UNIQUE (key),
    CONSTRAINT "governance_policies_pkey" PRIMARY KEY (id)
);

CREATE TABLE "governance_waivers" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "application_id" TEXT NOT NULL,
    "policy_key" TEXT NOT NULL,
    "rule_id" TEXT NOT NULL DEFAULT ('*'),
    "scope_ref" TEXT NOT NULL DEFAULT ('*'),
    "reason" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "requested_by" TEXT NOT NULL,
    "approved_by" TEXT,
    "expires_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "governance_waivers_application_id_fkey" FOREIGN KEY (application_id) REFERENCES governance_applications(id) ON DELETE CASCADE,
    CONSTRAINT "governance_waivers_pkey" PRIMARY KEY (id)
);

CREATE TABLE "groups" (
    "migration_metadata" TEXT CHECK (migration_metadata IS NULL OR json_valid(migration_metadata)),
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "description" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "external_source" TEXT CHECK (length("external_source") <= 64),
    "external_provider_id" TEXT,
    CONSTRAINT "groups_name_key" UNIQUE (name),
    CONSTRAINT "groups_pkey" PRIMARY KEY (id)
);

CREATE TABLE "image_builds" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "image" TEXT NOT NULL,
    "tag" TEXT NOT NULL,
    "spec" TEXT NOT NULL CHECK (("spec" IS NULL OR json_valid("spec"))),
    "containerfile" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('queued'),
    "digest" TEXT,
    "log" TEXT NOT NULL DEFAULT (''),
    "error" TEXT,
    "requested_by" TEXT,
    "requested_by_name" TEXT NOT NULL DEFAULT (''),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "started_at" TEXT,
    "finished_at" TEXT,
    CONSTRAINT "image_builds_pkey" PRIMARY KEY (id),
    CONSTRAINT "image_builds_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "image_builds_requested_by_fkey" FOREIGN KEY (requested_by) REFERENCES users(id) ON DELETE SET NULL
);

CREATE TABLE "incus_upload_sessions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "user_id" TEXT NOT NULL,
    "artifact_path" TEXT NOT NULL,
    "product" TEXT NOT NULL,
    "version" TEXT NOT NULL,
    "filename" TEXT NOT NULL,
    "bytes_received" INTEGER NOT NULL DEFAULT (0),
    "storage_temp_path" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "status" TEXT NOT NULL DEFAULT ('receiving') CHECK (length("status") <= 20),
    "finalize_error" TEXT,
    "artifact_id" TEXT,
    "finalize_token" TEXT,
    "finalize_claimed_until" TEXT,
    "finalize_phase" TEXT,
    "staged_parts" TEXT CHECK (("staged_parts" IS NULL OR json_valid("staged_parts"))),
    CONSTRAINT "incus_upload_sessions_pkey" PRIMARY KEY (id),
    CONSTRAINT "incus_upload_sessions_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "incus_upload_sessions_status_check" CHECK (((status) IN ('receiving', 'finalizing', 'completed', 'failed'))),
    CONSTRAINT "incus_upload_sessions_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "instance_storage_stats" (
    "id" INTEGER NOT NULL DEFAULT (true) CHECK ("id" IN (0,1)),
    "unique_bytes" INTEGER NOT NULL DEFAULT (0),
    "dedup_scope" TEXT NOT NULL,
    "computed_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "instance_storage_stats_id_check" CHECK (id),
    CONSTRAINT "instance_storage_stats_pkey" PRIMARY KEY (id)
);

CREATE TABLE "ldap_configs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "server_url" TEXT NOT NULL CHECK (length("server_url") <= 2048),
    "bind_dn" TEXT CHECK (length("bind_dn") <= 512),
    "bind_password_encrypted" TEXT CHECK (length("bind_password_encrypted") <= 1024),
    "user_base_dn" TEXT NOT NULL CHECK (length("user_base_dn") <= 512),
    "user_filter" TEXT NOT NULL DEFAULT ('(uid={0})') CHECK (length("user_filter") <= 512),
    "group_base_dn" TEXT CHECK (length("group_base_dn") <= 512),
    "group_filter" TEXT CHECK (length("group_filter") <= 512),
    "email_attribute" TEXT NOT NULL DEFAULT ('mail') CHECK (length("email_attribute") <= 100),
    "display_name_attribute" TEXT NOT NULL DEFAULT ('cn') CHECK (length("display_name_attribute") <= 100),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "priority" INTEGER NOT NULL DEFAULT (0),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "username_attribute" TEXT NOT NULL DEFAULT ('uid') CHECK (length("username_attribute") <= 100),
    "groups_attribute" TEXT NOT NULL DEFAULT ('memberOf') CHECK (length("groups_attribute") <= 100),
    "admin_group_dn" TEXT CHECK (length("admin_group_dn") <= 512),
    "use_starttls" INTEGER NOT NULL DEFAULT (false) CHECK ("use_starttls" IN (0,1)),
    "insecure_skip_verify" INTEGER NOT NULL DEFAULT (false) CHECK ("insecure_skip_verify" IN (0,1)),
    "ca_certificate" TEXT,
    "env_owned_fields" TEXT CHECK (("env_owned_fields" IS NULL OR json_valid("env_owned_fields"))),
    CONSTRAINT "ldap_configs_name_key" UNIQUE (name),
    CONSTRAINT "ldap_configs_pkey" PRIMARY KEY (id)
);

CREATE TABLE "lfs_locks" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "path" TEXT NOT NULL,
    "ref_name" TEXT,
    "owner_id" TEXT NOT NULL,
    "owner_name" TEXT NOT NULL,
    "locked_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "lfs_locks_owner_id_fkey" FOREIGN KEY (owner_id) REFERENCES users(id) ON DELETE CASCADE,
    CONSTRAINT "lfs_locks_pkey" PRIMARY KEY (id),
    CONSTRAINT "lfs_locks_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "lfs_locks_repository_id_path_key" UNIQUE (repository_id, path)
);

CREATE TABLE "license_policies" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT,
    "name" TEXT NOT NULL CHECK (length("name") <= 200),
    "description" TEXT,
    "allowed_licenses" TEXT DEFAULT ('[]') CHECK (("allowed_licenses" IS NULL OR json_valid("allowed_licenses"))),
    "denied_licenses" TEXT DEFAULT ('[]') CHECK (("denied_licenses" IS NULL OR json_valid("denied_licenses"))),
    "allow_unknown" INTEGER NOT NULL DEFAULT (true) CHECK ("allow_unknown" IN (0,1)),
    "action" TEXT NOT NULL DEFAULT ('warn') CHECK (length("action") <= 20),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "license_policies_action_check" CHECK (((action) IN ('allow', 'warn', 'block'))),
    CONSTRAINT "license_policies_pkey" PRIMARY KEY (id),
    CONSTRAINT "license_policies_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "lifecycle_policies" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT,
    "name" TEXT NOT NULL,
    "description" TEXT,
    "enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("enabled" IN (0,1)),
    "policy_type" TEXT NOT NULL,
    "config" TEXT NOT NULL DEFAULT ('{}') CHECK (("config" IS NULL OR json_valid("config"))),
    "priority" INTEGER NOT NULL DEFAULT (0),
    "last_run_at" TEXT,
    "last_run_items_removed" INTEGER DEFAULT (0),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "cron_schedule" TEXT,
    "applies_to_all" INTEGER NOT NULL DEFAULT (false) CHECK ("applies_to_all" IN (0,1)),
    CONSTRAINT "lifecycle_policies_config_exclude_is_object" CHECK ((((config -> 'exclude') IS NULL) OR (json_type((config -> 'exclude')) = 'object'))),
    CONSTRAINT "lifecycle_policies_pkey" PRIMARY KEY (id),
    CONSTRAINT "lifecycle_policies_policy_type_check" CHECK ((policy_type IN ('max_age_days', 'max_versions', 'no_downloads_days', 'tag_pattern_keep', 'tag_pattern_delete', 'size_quota_bytes', 'composite'))),
    CONSTRAINT "lifecycle_policies_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE SET NULL
);

CREATE TABLE "lifecycle_policy_repositories" (
    "policy_id" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    CONSTRAINT "lifecycle_policy_repositories_pkey" PRIMARY KEY (policy_id, repository_id),
    CONSTRAINT "lifecycle_policy_repositories_policy_id_fkey" FOREIGN KEY (policy_id) REFERENCES lifecycle_policies(id) ON DELETE CASCADE,
    CONSTRAINT "lifecycle_policy_repositories_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "manifest_blob_refs" (
    "manifest_digest" TEXT NOT NULL,
    "blob_digest" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "kind" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "manifest_blob_refs_pkey" PRIMARY KEY (manifest_digest, blob_digest, repository_id),
    CONSTRAINT "manifest_blob_refs_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "maven_flat_object_owner" (
    "storage_key" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "source" TEXT NOT NULL,
    "created_at" TEXT DEFAULT (clock_time()),
    "storage_backend" TEXT NOT NULL,
    CONSTRAINT "maven_flat_object_owner_backend_key_pkey" PRIMARY KEY (storage_backend, storage_key),
    CONSTRAINT "maven_flat_object_owner_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "mcp_capability_snapshots" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "artifact_id" TEXT NOT NULL,
    "server_name" TEXT NOT NULL,
    "server_version" TEXT NOT NULL,
    "source" TEXT NOT NULL,
    "provenance" TEXT NOT NULL,
    "origin" TEXT,
    "reported_by" TEXT,
    "auth_state" TEXT NOT NULL DEFAULT ('none'),
    "outcome" TEXT NOT NULL DEFAULT ('ok'),
    "protocol_version" TEXT,
    "observed_at" TEXT NOT NULL,
    "ttl_ms" INTEGER,
    "cache_scope" TEXT,
    "tools" TEXT NOT NULL DEFAULT ('[]') CHECK (("tools" IS NULL OR json_valid("tools"))),
    "resources" TEXT NOT NULL DEFAULT ('[]') CHECK (("resources" IS NULL OR json_valid("resources"))),
    "prompts" TEXT NOT NULL DEFAULT ('[]') CHECK (("prompts" IS NULL OR json_valid("prompts"))),
    "instructions" TEXT,
    "tools_hash" TEXT NOT NULL,
    "content_hash" TEXT NOT NULL,
    "worker_version" TEXT,
    "details" TEXT NOT NULL DEFAULT ('{}') CHECK (("details" IS NULL OR json_valid("details"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "last_seen_at" TEXT,
    CONSTRAINT "mcp_capability_snapshots_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "mcp_capability_snapshots_auth_state_check" CHECK ((auth_state IN ('none', 'auth_required', 'caller_specific', 'unknown'))),
    CONSTRAINT "mcp_capability_snapshots_outcome_check" CHECK ((outcome IN ('ok', 'auth_required', 'rate_limited', 'timeout', 'start_failed', 'needs_config', 'refused', 'unsupported', 'error'))),
    CONSTRAINT "mcp_capability_snapshots_pkey" PRIMARY KEY (id),
    CONSTRAINT "mcp_capability_snapshots_reported_by_fkey" FOREIGN KEY (reported_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "mcp_capability_snapshots_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "mcp_capability_snapshots_source_check" CHECK ((source IN ('publisher_declared', 'ci_reported', 'gateway_reported', 'remote_probe', 'sandbox_run')))
);

CREATE TABLE "mcp_ci_sessions" (
    "token_sha256" TEXT NOT NULL,
    "user_id" TEXT NOT NULL,
    "claims" TEXT NOT NULL DEFAULT ('{}') CHECK (("claims" IS NULL OR json_valid("claims"))),
    "expires_at" TEXT NOT NULL,
    CONSTRAINT "mcp_ci_sessions_pkey" PRIMARY KEY (token_sha256),
    CONSTRAINT "mcp_ci_sessions_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "mcp_introspection_jobs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "artifact_id" TEXT NOT NULL,
    "kind" TEXT NOT NULL,
    "target_key" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "attempts" INTEGER NOT NULL DEFAULT (0),
    "max_attempts" INTEGER NOT NULL DEFAULT (3),
    "not_before" TEXT NOT NULL DEFAULT (clock_time()),
    "claimed_by" TEXT,
    "claimed_at" TEXT,
    "lease_expires_at" TEXT,
    "claim_token_hash" TEXT,
    "requested_by" TEXT,
    "last_error" TEXT,
    "snapshot_id" TEXT,
    "completed_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "gate_releases" INTEGER NOT NULL DEFAULT (0),
    "claimed_by_user_id" TEXT,
    CONSTRAINT "mcp_introspection_jobs_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "mcp_introspection_jobs_claimed_by_user_id_fkey" FOREIGN KEY (claimed_by_user_id) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "mcp_introspection_jobs_kind_check" CHECK ((kind IN ('remote_probe', 'sandbox_run'))),
    CONSTRAINT "mcp_introspection_jobs_pkey" PRIMARY KEY (id),
    CONSTRAINT "mcp_introspection_jobs_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "mcp_introspection_jobs_requested_by_fkey" FOREIGN KEY (requested_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "mcp_introspection_jobs_snapshot_id_fkey" FOREIGN KEY (snapshot_id) REFERENCES mcp_capability_snapshots(id) ON DELETE SET NULL,
    CONSTRAINT "mcp_introspection_jobs_status_check" CHECK ((status IN ('pending', 'claimed', 'completed', 'failed', 'cancelled')))
);

CREATE TABLE "mcp_namespace_proofs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "namespace" TEXT NOT NULL,
    "domain" TEXT NOT NULL,
    "method" TEXT NOT NULL,
    "token" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "last_error" TEXT,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "last_checked_at" TEXT,
    "verified_at" TEXT,
    CONSTRAINT "mcp_namespace_proofs_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "mcp_namespace_proofs_method_check" CHECK ((method IN ('dns', 'http'))),
    CONSTRAINT "mcp_namespace_proofs_pkey" PRIMARY KEY (id),
    CONSTRAINT "mcp_namespace_proofs_status_check" CHECK ((status IN ('pending', 'verified', 'failed')))
);

CREATE TABLE "mcp_remote_seed_jobs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "items" TEXT NOT NULL CHECK (("items" IS NULL OR json_valid("items"))),
    "reason" TEXT,
    "error" TEXT,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "started_at" TEXT,
    "finished_at" TEXT,
    CONSTRAINT "mcp_remote_seed_jobs_pkey" PRIMARY KEY (id),
    CONSTRAINT "mcp_remote_seed_jobs_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "mcp_remote_seed_jobs_status_check" CHECK ((status IN ('pending', 'running', 'completed', 'failed')))
);

CREATE TABLE "mcp_remote_sync_state" (
    "repository_id" TEXT NOT NULL,
    "updated_since" TEXT,
    "resume_cursor" TEXT,
    "resume_since" TEXT,
    "last_started_at" TEXT,
    "last_finished_at" TEXT,
    "last_succeeded_at" TEXT,
    "last_error" TEXT,
    "last_summary" TEXT NOT NULL DEFAULT ('{}') CHECK (("last_summary" IS NULL OR json_valid("last_summary"))),
    CONSTRAINT "mcp_remote_sync_state_pkey" PRIMARY KEY (repository_id),
    CONSTRAINT "mcp_remote_sync_state_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "mcp_resolve_jobs" (
    "artifact_id" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "requested_by" TEXT,
    "attempts" INTEGER NOT NULL DEFAULT (0),
    "next_attempt_at" TEXT NOT NULL DEFAULT (clock_time()),
    "claim_token" TEXT,
    "claimed_by" TEXT,
    "claim_expires_at" TEXT,
    "last_error" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "mcp_resolve_jobs_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "mcp_resolve_jobs_pkey" PRIMARY KEY (artifact_id),
    CONSTRAINT "mcp_resolve_jobs_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "mcp_version_tombstones" (
    "repository_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "version" TEXT NOT NULL,
    "first_artifact_id" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "mcp_version_tombstones_pkey" PRIMARY KEY (repository_id, name, version),
    CONSTRAINT "mcp_version_tombstones_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "migration_items" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "job_id" TEXT NOT NULL,
    "item_type" TEXT NOT NULL CHECK (length("item_type") <= 50),
    "source_path" TEXT NOT NULL,
    "target_path" TEXT,
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK (length("status") <= 50),
    "size_bytes" INTEGER DEFAULT (0),
    "checksum_source" TEXT CHECK (length("checksum_source") <= 64),
    "checksum_target" TEXT CHECK (length("checksum_target") <= 64),
    "metadata" TEXT CHECK (("metadata" IS NULL OR json_valid("metadata"))),
    "error_message" TEXT,
    "retry_count" INTEGER DEFAULT (0),
    "started_at" TEXT,
    "completed_at" TEXT,
    CONSTRAINT "migration_items_item_type_check" CHECK (((item_type) IN ('repository', 'artifact', 'user', 'group', 'permission', 'property'))),
    CONSTRAINT "migration_items_job_id_fkey" FOREIGN KEY (job_id) REFERENCES migration_jobs(id) ON DELETE CASCADE,
    CONSTRAINT "migration_items_pkey" PRIMARY KEY (id),
    CONSTRAINT "migration_items_status_check" CHECK (((status) IN ('pending', 'in_progress', 'completed', 'failed', 'skipped')))
);

CREATE TABLE "migration_jobs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "source_connection_id" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK (length("status") <= 50),
    "job_type" TEXT NOT NULL DEFAULT ('full') CHECK (length("job_type") <= 50),
    "config" TEXT NOT NULL DEFAULT ('{}') CHECK (("config" IS NULL OR json_valid("config"))),
    "total_items" INTEGER DEFAULT (0),
    "completed_items" INTEGER DEFAULT (0),
    "failed_items" INTEGER DEFAULT (0),
    "skipped_items" INTEGER DEFAULT (0),
    "total_bytes" INTEGER DEFAULT (0),
    "transferred_bytes" INTEGER DEFAULT (0),
    "started_at" TEXT,
    "finished_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "created_by" TEXT,
    "error_summary" TEXT,
    "claimed_by" TEXT,
    "claim_token" TEXT,
    "claim_expires_at" TEXT,
    CONSTRAINT "migration_jobs_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "migration_jobs_job_type_check" CHECK (((job_type) IN ('full', 'incremental', 'assessment'))),
    CONSTRAINT "migration_jobs_pkey" PRIMARY KEY (id),
    CONSTRAINT "migration_jobs_source_connection_id_fkey" FOREIGN KEY (source_connection_id) REFERENCES source_connections(id),
    CONSTRAINT "migration_jobs_status_check" CHECK (((status) IN ('pending', 'assessing', 'ready', 'running', 'paused', 'completed', 'completed_with_errors', 'failed', 'cancelled')))
);

CREATE TABLE "migration_reports" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "job_id" TEXT NOT NULL,
    "generated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "summary" TEXT NOT NULL DEFAULT ('{}') CHECK (("summary" IS NULL OR json_valid("summary"))),
    "warnings" TEXT NOT NULL DEFAULT ('[]') CHECK (("warnings" IS NULL OR json_valid("warnings"))),
    "errors" TEXT NOT NULL DEFAULT ('[]') CHECK (("errors" IS NULL OR json_valid("errors"))),
    "recommendations" TEXT NOT NULL DEFAULT ('[]') CHECK (("recommendations" IS NULL OR json_valid("recommendations"))),
    CONSTRAINT "migration_reports_job_id_fkey" FOREIGN KEY (job_id) REFERENCES migration_jobs(id) ON DELETE CASCADE,
    CONSTRAINT "migration_reports_job_id_key" UNIQUE (job_id),
    CONSTRAINT "migration_reports_pkey" PRIMARY KEY (id)
);

CREATE TABLE "nexus_apt_debs" (
    "artifact_id" TEXT NOT NULL,
    "sha256" TEXT NOT NULL,
    "deb" TEXT NOT NULL CHECK (("deb" IS NULL OR json_valid("deb"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_apt_debs_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "nexus_apt_debs_pkey" PRIMARY KEY (artifact_id)
);

CREATE TABLE "nexus_apt_snapshots" (
    "repository_id" TEXT NOT NULL,
    "snapshot_id" TEXT NOT NULL,
    "path" TEXT NOT NULL,
    "content" BLOB NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_apt_snapshots_pkey" PRIMARY KEY (repository_id, snapshot_id, path),
    CONSTRAINT "nexus_apt_snapshots_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_asset_extra" (
    "artifact_id" TEXT NOT NULL,
    "digests_for" TEXT CHECK (length("digests_for") <= 64),
    "checksum_md5" TEXT CHECK (length("checksum_md5") <= 32),
    "checksum_sha1" TEXT CHECK (length("checksum_sha1") <= 40),
    "checksum_sha512" TEXT CHECK (length("checksum_sha512") <= 128),
    "uploader_ip" TEXT CHECK (length("uploader_ip") <= 64),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_asset_extra_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "nexus_asset_extra_pkey" PRIMARY KEY (artifact_id)
);

CREATE TABLE "nexus_blob_stores" (
    "name" TEXT NOT NULL,
    "name_lower" TEXT NOT NULL,
    "type" TEXT NOT NULL DEFAULT ('File'),
    "path" TEXT NOT NULL,
    "soft_quota" TEXT CHECK (("soft_quota" IS NULL OR json_valid("soft_quota"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_blob_stores_name_lower_key" UNIQUE (name_lower),
    CONSTRAINT "nexus_blob_stores_pkey" PRIMARY KEY (name)
);

CREATE TABLE "nexus_capabilities" (
    "id" TEXT NOT NULL,
    "type" TEXT NOT NULL,
    "enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("enabled" IN (0,1)),
    "notes" TEXT,
    "properties" TEXT NOT NULL DEFAULT ('{}') CHECK (("properties" IS NULL OR json_valid("properties"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_capabilities_pkey" PRIMARY KEY (id)
);

CREATE TABLE "nexus_cargo_yanked" (
    "repository_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "version" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_cargo_yanked_pkey" PRIMARY KEY (repository_id, name, version),
    CONSTRAINT "nexus_cargo_yanked_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_cleanup_policies" (
    "lifecycle_policy_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "name_lower" TEXT NOT NULL,
    "format" TEXT NOT NULL,
    "notes" TEXT,
    "criteria" TEXT NOT NULL DEFAULT ('{}') CHECK (("criteria" IS NULL OR json_valid("criteria"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_cleanup_policies_lifecycle_policy_id_fkey" FOREIGN KEY (lifecycle_policy_id) REFERENCES lifecycle_policies(id) ON DELETE CASCADE,
    CONSTRAINT "nexus_cleanup_policies_name_key" UNIQUE (name),
    CONSTRAINT "nexus_cleanup_policies_pkey" PRIMARY KEY (lifecycle_policy_id)
);

CREATE TABLE "nexus_cleanup_runs" (
    "id" TEXT NOT NULL,
    "repository" TEXT NOT NULL,
    "policy" TEXT,
    "status" TEXT NOT NULL,
    "components_deleted" INTEGER,
    "component_count" INTEGER,
    "duration_ms" INTEGER,
    "error" TEXT,
    "dry_run" INTEGER NOT NULL DEFAULT (false) CHECK ("dry_run" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_cleanup_runs_pkey" PRIMARY KEY (id)
);

CREATE TABLE "nexus_content_selectors" (
    "name" TEXT NOT NULL,
    "description" TEXT,
    "expression" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_content_selectors_pkey" PRIMARY KEY (name)
);

CREATE TABLE "nexus_docker_blob_sha1" (
    "digest" TEXT NOT NULL,
    "sha1" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_docker_blob_sha1_pkey" PRIMARY KEY (digest)
);

CREATE TABLE "nexus_docker_digests" (
    "sha256" TEXT NOT NULL CHECK (length("sha256") <= 64),
    "checksum_md5" TEXT NOT NULL CHECK (length("checksum_md5") <= 32),
    "checksum_sha1" TEXT NOT NULL CHECK (length("checksum_sha1") <= 40),
    "checksum_sha512" TEXT NOT NULL CHECK (length("checksum_sha512") <= 128),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_docker_digests_pkey" PRIMARY KEY (sha256)
);

CREATE TABLE "nexus_docker_v1_images" (
    "repository_id" TEXT NOT NULL,
    "image_id" TEXT NOT NULL,
    "json" TEXT NOT NULL,
    "parent" TEXT,
    "layer_key" TEXT,
    "layer_size" INTEGER,
    "payload_checksum" TEXT,
    "checksum" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_docker_v1_images_pkey" PRIMARY KEY (repository_id, image_id),
    CONSTRAINT "nexus_docker_v1_images_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_docker_v1_repos" (
    "repository_id" TEXT NOT NULL,
    "namespace" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "images" TEXT NOT NULL DEFAULT ('[]') CHECK (("images" IS NULL OR json_valid("images"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_docker_v1_repos_pkey" PRIMARY KEY (repository_id, namespace, name),
    CONSTRAINT "nexus_docker_v1_repos_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_docker_v1_tags" (
    "repository_id" TEXT NOT NULL,
    "namespace" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "tag" TEXT NOT NULL,
    "image_id" TEXT NOT NULL,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_docker_v1_tags_pkey" PRIMARY KEY (repository_id, namespace, name, tag),
    CONSTRAINT "nexus_docker_v1_tags_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_go_served" (
    "repository_id" TEXT NOT NULL,
    "module" TEXT NOT NULL,
    "file" TEXT NOT NULL,
    "served_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_go_served_pkey" PRIMARY KEY (repository_id, module, file),
    CONSTRAINT "nexus_go_served_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_ldap_config" (
    "ldap_id" TEXT NOT NULL,
    "position" INTEGER NOT NULL,
    "config" TEXT NOT NULL CHECK (("config" IS NULL OR json_valid("config"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_ldap_config_ldap_id_fkey" FOREIGN KEY (ldap_id) REFERENCES ldap_configs(id) ON DELETE CASCADE,
    CONSTRAINT "nexus_ldap_config_pkey" PRIMARY KEY (ldap_id)
);

CREATE TABLE "nexus_maven_files" (
    "repository_id" TEXT NOT NULL,
    "path" TEXT NOT NULL,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_maven_files_pkey" PRIMARY KEY (repository_id, path),
    CONSTRAINT "nexus_maven_files_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_negative_cache" (
    "repository_id" TEXT NOT NULL,
    "path" TEXT NOT NULL,
    "cached_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_negative_cache_pkey" PRIMARY KEY (repository_id, path),
    CONSTRAINT "nexus_negative_cache_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_npm_packages" (
    "repository_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "doc" TEXT NOT NULL CHECK (("doc" IS NULL OR json_valid("doc"))),
    "rev" INTEGER NOT NULL DEFAULT (1),
    "tarball_meta" TEXT NOT NULL DEFAULT ('{}') CHECK (("tarball_meta" IS NULL OR json_valid("tarball_meta"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "modified_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_npm_packages_pkey" PRIMARY KEY (repository_id, name),
    CONSTRAINT "nexus_npm_packages_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_nuget_nuspecs" (
    "artifact_id" TEXT NOT NULL,
    "sha256" TEXT NOT NULL,
    "nuspec" BLOB NOT NULL,
    "sha512" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_nuget_nuspecs_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "nexus_nuget_nuspecs_pkey" PRIMARY KEY (artifact_id)
);

CREATE TABLE "nexus_permission_grants" (
    "permission_id" TEXT NOT NULL,
    CONSTRAINT "nexus_permission_grants_permission_id_fkey" FOREIGN KEY (permission_id) REFERENCES permissions(id) ON DELETE CASCADE,
    CONSTRAINT "nexus_permission_grants_pkey" PRIMARY KEY (permission_id)
);

CREATE TABLE "nexus_privileges" (
    "name" TEXT NOT NULL,
    "type" TEXT NOT NULL,
    "description" TEXT NOT NULL DEFAULT (''),
    "read_only" INTEGER NOT NULL DEFAULT (false) CHECK ("read_only" IN (0,1)),
    "attrs" TEXT NOT NULL DEFAULT ('{}') CHECK (("attrs" IS NULL OR json_valid("attrs"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_privileges_pkey" PRIMARY KEY (name)
);

CREATE TABLE "nexus_pypi_uploads" (
    "artifact_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "form" TEXT NOT NULL DEFAULT ('{}') CHECK (("form" IS NULL OR json_valid("form"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_pypi_uploads_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "nexus_pypi_uploads_pkey" PRIMARY KEY (artifact_id)
);

CREATE TABLE "nexus_realm_tokens" (
    "user_id" TEXT NOT NULL,
    "realm" TEXT NOT NULL,
    "key" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "key_sealed" TEXT,
    CONSTRAINT "nexus_realm_tokens_pkey" PRIMARY KEY (user_id, realm),
    CONSTRAINT "nexus_realm_tokens_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_repair_plan_details" (
    "id" INTEGER PRIMARY KEY AUTOINCREMENT,
    "plan_id" INTEGER NOT NULL,
    "blob_id" TEXT NOT NULL,
    "repository" TEXT,
    "date_path_ref" TEXT,
    "path" TEXT,
    "action" TEXT NOT NULL,
    "state" TEXT NOT NULL DEFAULT ('PLANNED'),
    "reason" TEXT,
    "asset_name" TEXT,
    CONSTRAINT "nexus_repair_plan_details_plan_id_fkey" FOREIGN KEY (plan_id) REFERENCES nexus_repair_plans(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_repair_plans" (
    "id" INTEGER PRIMARY KEY AUTOINCREMENT,
    "task_id" TEXT NOT NULL,
    "repository" TEXT,
    "blob_store" TEXT NOT NULL,
    "state" TEXT NOT NULL DEFAULT ('PLANNED'),
    "created" TEXT NOT NULL DEFAULT (clock_time()),
    "started" TEXT,
    "configuration" TEXT NOT NULL DEFAULT ('{}') CHECK (("configuration" IS NULL OR json_valid("configuration")))
);

CREATE TABLE "nexus_repo_config" (
    "repository_id" TEXT NOT NULL,
    "nexus_format" TEXT NOT NULL,
    "nexus_type" TEXT NOT NULL,
    "name_lower" TEXT NOT NULL,
    "document" TEXT NOT NULL DEFAULT ('{}') CHECK (("document" IS NULL OR json_valid("document"))),
    "blob_store" TEXT NOT NULL DEFAULT ('default'),
    "routing_rule" TEXT,
    "http_port" INTEGER,
    "https_port" INTEGER,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_repo_config_http_port_key" UNIQUE (http_port),
    CONSTRAINT "nexus_repo_config_https_port_key" UNIQUE (https_port),
    CONSTRAINT "nexus_repo_config_name_lower_key" UNIQUE (name_lower),
    CONSTRAINT "nexus_repo_config_pkey" PRIMARY KEY (repository_id),
    CONSTRAINT "nexus_repo_config_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_role_config" (
    "role_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "source" TEXT NOT NULL DEFAULT ('default'),
    "privileges" TEXT NOT NULL DEFAULT ('[]') CHECK (("privileges" IS NULL OR json_valid("privileges"))),
    "child_roles" TEXT NOT NULL DEFAULT ('[]') CHECK (("child_roles" IS NULL OR json_valid("child_roles"))),
    "read_only" INTEGER NOT NULL DEFAULT (false) CHECK ("read_only" IN (0,1)),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_role_config_pkey" PRIMARY KEY (role_id),
    CONSTRAINT "nexus_role_config_role_id_fkey" FOREIGN KEY (role_id) REFERENCES roles(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_routing_rules" (
    "name" TEXT NOT NULL,
    "description" TEXT NOT NULL DEFAULT (''),
    "mode" TEXT NOT NULL,
    "matchers" TEXT NOT NULL CHECK (("matchers" IS NULL OR json_valid("matchers"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_routing_rules_mode_check" CHECK ((mode IN ('ALLOW', 'BLOCK'))),
    CONSTRAINT "nexus_routing_rules_pkey" PRIMARY KEY (name)
);

CREATE TABLE "nexus_rubygems_specs" (
    "artifact_id" TEXT NOT NULL,
    "sha256" TEXT NOT NULL,
    "spec" TEXT NOT NULL CHECK (("spec" IS NULL OR json_valid("spec"))),
    "sha1" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_rubygems_specs_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "nexus_rubygems_specs_pkey" PRIMARY KEY (artifact_id)
);

CREATE TABLE "nexus_sessions" (
    "id" TEXT NOT NULL,
    "user_id" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "last_seen" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_sessions_pkey" PRIMARY KEY (id),
    CONSTRAINT "nexus_sessions_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_settings" (
    "key" TEXT NOT NULL,
    "value" TEXT NOT NULL CHECK (("value" IS NULL OR json_valid("value"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_settings_pkey" PRIMARY KEY (key)
);

CREATE TABLE "nexus_tasks" (
    "id" TEXT NOT NULL,
    "type" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("enabled" IN (0,1)),
    "alert_email" TEXT,
    "notification_condition" TEXT NOT NULL DEFAULT ('FAILURE'),
    "properties" TEXT NOT NULL DEFAULT ('{}') CHECK (("properties" IS NULL OR json_valid("properties"))),
    "frequency" TEXT NOT NULL DEFAULT ('{"schedule": "manual"}') CHECK (("frequency" IS NULL OR json_valid("frequency"))),
    "next_run" TEXT,
    "last_run" TEXT,
    "last_result" TEXT,
    "state" TEXT NOT NULL DEFAULT ('WAITING'),
    "message" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_tasks_pkey" PRIMARY KEY (id)
);

CREATE TABLE "nexus_truststore" (
    "fingerprint" TEXT NOT NULL,
    "pem" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_truststore_pkey" PRIMARY KEY (fingerprint)
);

CREATE TABLE "nexus_user_config" (
    "user_id" TEXT NOT NULL,
    "first_name" TEXT NOT NULL DEFAULT (''),
    "last_name" TEXT NOT NULL DEFAULT (''),
    "email_address" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('active'),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_user_config_pkey" PRIMARY KEY (user_id),
    CONSTRAINT "nexus_user_config_status_check" CHECK ((status IN ('active', 'locked', 'disabled', 'changepassword'))),
    CONSTRAINT "nexus_user_config_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "nexus_yum_rpms" (
    "artifact_id" TEXT NOT NULL,
    "sha256" TEXT NOT NULL,
    "rpm" TEXT NOT NULL CHECK (("rpm" IS NULL OR json_valid("rpm"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "nexus_yum_rpms_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "nexus_yum_rpms_pkey" PRIMARY KEY (artifact_id)
);

CREATE TABLE "npm_dist_tags" (
    "repository_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "tags" TEXT NOT NULL DEFAULT ('{}') CHECK (("tags" IS NULL OR json_valid("tags"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "npm_dist_tags_pkey" PRIMARY KEY (repository_id, name),
    CONSTRAINT "npm_dist_tags_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "oci_blobs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "digest" TEXT NOT NULL,
    "size_bytes" INTEGER NOT NULL,
    "storage_key" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "pending_delete_at" TEXT,
    CONSTRAINT "oci_blobs_pkey" PRIMARY KEY (id),
    CONSTRAINT "oci_blobs_repository_id_digest_key" UNIQUE (repository_id, digest),
    CONSTRAINT "oci_blobs_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "oci_gc_candidates" (
    "id" INTEGER PRIMARY KEY AUTOINCREMENT,
    "storage_key" TEXT NOT NULL,
    "storage_backend" TEXT NOT NULL,
    "storage_path" TEXT NOT NULL DEFAULT (''),
    "source_repository_id" TEXT,
    "recorded_at" TEXT NOT NULL DEFAULT (clock_time()),
    "leased_at" TEXT
);

CREATE TABLE "oci_image_blobs" (
    "repository_id" TEXT NOT NULL,
    "image" TEXT NOT NULL,
    "digest" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "oci_image_blobs_pkey" PRIMARY KEY (repository_id, image, digest),
    CONSTRAINT "oci_image_blobs_repository_id_digest_fkey" FOREIGN KEY (repository_id, digest) REFERENCES oci_blobs(repository_id, digest) ON DELETE CASCADE
);

CREATE TABLE "oci_image_manifests" (
    "repository_id" TEXT NOT NULL,
    "image" TEXT NOT NULL,
    "digest" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "oci_image_manifests_pkey" PRIMARY KEY (repository_id, image, digest),
    CONSTRAINT "oci_image_manifests_repository_id_digest_fkey" FOREIGN KEY (repository_id, digest) REFERENCES oci_manifests(repository_id, digest) ON DELETE CASCADE
);

CREATE TABLE "oci_image_scope_backfill" (
    "repository_id" TEXT NOT NULL,
    "completed_at" TEXT NOT NULL DEFAULT (clock_time()),
    "last_scanned_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "oci_image_scope_backfill_pkey" PRIMARY KEY (repository_id),
    CONSTRAINT "oci_image_scope_backfill_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "oci_manifest_refs" (
    "parent_digest" TEXT NOT NULL,
    "child_digest" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "oci_manifest_refs_pkey" PRIMARY KEY (parent_digest, child_digest, repository_id),
    CONSTRAINT "oci_manifest_refs_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "oci_manifest_subjects" (
    "repository_id" TEXT NOT NULL,
    "manifest_digest" TEXT NOT NULL,
    "subject_digest" TEXT NOT NULL,
    "media_type" TEXT NOT NULL,
    "artifact_type" TEXT,
    "size_bytes" INTEGER NOT NULL,
    "annotations" TEXT CHECK (("annotations" IS NULL OR json_valid("annotations"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "oci_manifest_subjects_pkey" PRIMARY KEY (repository_id, manifest_digest),
    CONSTRAINT "oci_manifest_subjects_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "oci_manifests" (
    "repository_id" TEXT NOT NULL,
    "digest" TEXT NOT NULL,
    "content_type" TEXT NOT NULL,
    "size_bytes" INTEGER NOT NULL,
    "subject_digest" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "last_referenced_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "oci_manifests_pkey" PRIMARY KEY (repository_id, digest),
    CONSTRAINT "oci_manifests_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "oci_manifests_size_bytes_check" CHECK ((size_bytes >= 0))
);

CREATE TABLE "oci_tags" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "tag" TEXT NOT NULL,
    "manifest_digest" TEXT NOT NULL,
    "manifest_content_type" TEXT NOT NULL DEFAULT (''),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "oci_tags_pkey" PRIMARY KEY (id),
    CONSTRAINT "oci_tags_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "oci_tags_repository_id_name_tag_key" UNIQUE (repository_id, name, tag)
);

CREATE TABLE "oci_upload_cleanup_keys" (
    "id" INTEGER PRIMARY KEY AUTOINCREMENT,
    "repository_id" TEXT NOT NULL,
    "upload_session_id" TEXT,
    "storage_key" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "storage_write_completed_at" TEXT,
    "claimed_by" TEXT,
    "claim_token" TEXT,
    "claim_expires_at" TEXT,
    "last_error" TEXT,
    "pending_delete_at" TEXT,
    "last_registered_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "oci_upload_cleanup_keys_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "oci_upload_parts" (
    "id" INTEGER PRIMARY KEY AUTOINCREMENT,
    "upload_session_id" TEXT NOT NULL,
    "part_index" INTEGER NOT NULL,
    "storage_key" TEXT NOT NULL,
    "size_bytes" INTEGER NOT NULL,
    "digest_sha256" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "chk_oci_upload_parts_part_index" CHECK ((part_index >= 0)),
    CONSTRAINT "chk_oci_upload_parts_size_bytes" CHECK ((size_bytes >= 0)),
    CONSTRAINT "oci_upload_parts_upload_session_id_fkey" FOREIGN KEY (upload_session_id) REFERENCES oci_upload_sessions(id) ON DELETE CASCADE,
    CONSTRAINT "oci_upload_parts_upload_session_id_part_index_key" UNIQUE (upload_session_id, part_index)
);

CREATE TABLE "oci_upload_sessions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "user_id" TEXT NOT NULL,
    "bytes_received" INTEGER NOT NULL DEFAULT (0),
    "storage_temp_key" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "computed_digest" TEXT,
    "state" TEXT NOT NULL DEFAULT ('open'),
    "state_token" TEXT,
    CONSTRAINT "chk_oci_upload_sessions_state" CHECK ((state IN ('open', 'committing'))),
    CONSTRAINT "oci_upload_sessions_pkey" PRIMARY KEY (id),
    CONSTRAINT "oci_upload_sessions_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "oci_upload_sessions_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "oidc_configs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "issuer_url" TEXT NOT NULL CHECK (length("issuer_url") <= 2048),
    "client_id" TEXT NOT NULL CHECK (length("client_id") <= 255),
    "client_secret_encrypted" TEXT NOT NULL CHECK (length("client_secret_encrypted") <= 1024),
    "scopes" TEXT NOT NULL DEFAULT ('["openid","profile","email"]') CHECK (("scopes" IS NULL OR json_valid("scopes"))),
    "attribute_mapping" TEXT NOT NULL DEFAULT ('{}') CHECK (("attribute_mapping" IS NULL OR json_valid("attribute_mapping"))),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "auto_create_users" INTEGER NOT NULL DEFAULT (true) CHECK ("auto_create_users" IN (0,1)),
    "pkce_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("pkce_enabled" IN (0,1)),
    "map_groups_to_groups" INTEGER NOT NULL DEFAULT (false) CHECK ("map_groups_to_groups" IN (0,1)),
    "allow_legacy_rsa_keys" INTEGER NOT NULL DEFAULT (false) CHECK ("allow_legacy_rsa_keys" IN (0,1)),
    "env_seeded" INTEGER NOT NULL DEFAULT (false) CHECK ("env_seeded" IN (0,1)),
    CONSTRAINT "oidc_configs_name_key" UNIQUE (name),
    CONSTRAINT "oidc_configs_pkey" PRIMARY KEY (id)
);

CREATE TABLE "package_analysis" (
    "artifact_id" TEXT NOT NULL,
    "format" TEXT NOT NULL,
    "status" TEXT NOT NULL,
    "reason" TEXT,
    "files_total" INTEGER,
    "files_read" INTEGER,
    "analyzed_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "package_analysis_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "package_analysis_pkey" PRIMARY KEY (artifact_id),
    CONSTRAINT "package_analysis_reason_present_when_incomplete" CHECK (((status = 'complete') OR (reason IS NOT NULL))),
    CONSTRAINT "package_analysis_status_check" CHECK ((status IN ('complete', 'partial', 'not_read', 'unsupported')))
);

CREATE TABLE "package_install_scripts" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "path" TEXT NOT NULL,
    "kind" TEXT NOT NULL,
    "size_bytes" INTEGER NOT NULL,
    "sha256" TEXT NOT NULL,
    "body" TEXT,
    "findings" TEXT CHECK (("findings" IS NULL OR json_valid("findings"))),
    "analysis_skipped_reason" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "package_install_scripts_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "package_install_scripts_pkey" PRIMARY KEY (id),
    CONSTRAINT "package_install_scripts_skip_reason_present" CHECK (((findings IS NOT NULL) OR (analysis_skipped_reason IS NOT NULL)))
);

CREATE TABLE "package_vendored_components" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "version" TEXT,
    "purl" TEXT,
    "source_url" TEXT,
    "git_url" TEXT,
    "git_rev" TEXT,
    "sha256" TEXT,
    "applied_patches" TEXT NOT NULL DEFAULT ('[]') CHECK (("applied_patches" IS NULL OR json_valid("applied_patches"))),
    "confidence" TEXT NOT NULL,
    "detection_method" TEXT,
    "soname" TEXT,
    "abi_version" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "package_vendored_components_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "package_vendored_components_confidence_check" CHECK ((confidence IN ('declared', 'inferred', 'unresolved'))),
    CONSTRAINT "package_vendored_components_pkey" PRIMARY KEY (id)
);

CREATE TABLE "package_versions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "package_id" TEXT NOT NULL,
    "version" TEXT NOT NULL,
    "size_bytes" INTEGER NOT NULL DEFAULT (0),
    "download_count" INTEGER NOT NULL DEFAULT (0),
    "checksum_sha256" TEXT NOT NULL CHECK (length("checksum_sha256") <= 64),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "package_versions_package_id_fkey" FOREIGN KEY (package_id) REFERENCES packages(id) ON DELETE CASCADE,
    CONSTRAINT "package_versions_package_id_version_key" UNIQUE (package_id, version),
    CONSTRAINT "package_versions_pkey" PRIMARY KEY (id)
);

CREATE TABLE "packages" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "version" TEXT NOT NULL,
    "description" TEXT,
    "size_bytes" INTEGER NOT NULL DEFAULT (0),
    "download_count" INTEGER NOT NULL DEFAULT (0),
    "metadata" TEXT CHECK (("metadata" IS NULL OR json_valid("metadata"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "packages_pkey" PRIMARY KEY (id),
    CONSTRAINT "packages_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "packages_repository_id_name_key" UNIQUE (repository_id, name)
);

CREATE TABLE "pacman_file_lists" (
    "artifact_id" TEXT NOT NULL,
    "files" TEXT NOT NULL CHECK (("files" IS NULL OR json_valid("files"))),
    CONSTRAINT "pacman_file_lists_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "pacman_file_lists_pkey" PRIMARY KEY (artifact_id)
);

CREATE TABLE "password_expiry_notifications" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "user_id" TEXT NOT NULL,
    "warning_days" INTEGER NOT NULL,
    "password_changed_at" TEXT NOT NULL,
    "sent_at" TEXT,
    "status" TEXT NOT NULL DEFAULT ('sent'),
    "claimed_by" TEXT,
    "claim_token" TEXT,
    "claimed_at" TEXT,
    "claim_expires_at" TEXT,
    "last_error" TEXT,
    CONSTRAINT "password_expiry_notifications_pkey" PRIMARY KEY (id),
    CONSTRAINT "password_expiry_notifications_state" CHECK ((((status = 'sent') AND (sent_at IS NOT NULL) AND (claim_token IS NULL) AND (claim_expires_at IS NULL)) OR ((status = 'claimed') AND (sent_at IS NULL) AND (claimed_by IS NOT NULL) AND (claim_token IS NOT NULL) AND (claimed_at IS NOT NULL) AND (claim_expires_at IS NOT NULL)) OR ((status = 'failed') AND (sent_at IS NULL) AND (claim_token IS NULL) AND (claim_expires_at IS NOT NULL)))),
    CONSTRAINT "password_expiry_notifications_status_check" CHECK ((status IN ('claimed', 'sent', 'failed'))),
    CONSTRAINT "password_expiry_notifications_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
    CONSTRAINT "password_expiry_notifications_user_id_warning_days_password_key" UNIQUE (user_id, warning_days, password_changed_at)
);

CREATE TABLE "password_history" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "user_id" TEXT NOT NULL,
    "password_hash" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "password_history_pkey" PRIMARY KEY (id),
    CONSTRAINT "password_history_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "peer_cache_entries" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "peer_instance_id" TEXT NOT NULL,
    "artifact_id" TEXT NOT NULL,
    "size_bytes" INTEGER NOT NULL,
    "last_accessed_at" TEXT NOT NULL DEFAULT (clock_time()),
    "access_count" INTEGER NOT NULL DEFAULT (1),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "edge_cache_entries_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "peer_cache_entries_peer_instance_id_artifact_id_key" UNIQUE (peer_instance_id, artifact_id),
    CONSTRAINT "peer_cache_entries_peer_instance_id_fkey" FOREIGN KEY (peer_instance_id) REFERENCES peer_instances(id) ON DELETE CASCADE,
    CONSTRAINT "peer_cache_entries_pkey" PRIMARY KEY (id)
);

CREATE TABLE "peer_connections" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "source_peer_id" TEXT NOT NULL,
    "target_peer_id" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('probing') CHECK ("status" IN ('active','probing','unreachable','disabled')),
    "latency_ms" INTEGER,
    "bandwidth_estimate_bps" INTEGER,
    "shared_artifacts_count" INTEGER NOT NULL DEFAULT (0),
    "shared_chunks_count" INTEGER NOT NULL DEFAULT (0),
    "last_probed_at" TEXT,
    "last_transfer_at" TEXT,
    "bytes_transferred_total" INTEGER NOT NULL DEFAULT (0),
    "transfer_success_count" INTEGER NOT NULL DEFAULT (0),
    "transfer_failure_count" INTEGER NOT NULL DEFAULT (0),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "peer_connections_no_self_link" CHECK ((source_peer_id <> target_peer_id)),
    CONSTRAINT "peer_connections_pkey" PRIMARY KEY (id),
    CONSTRAINT "peer_connections_source_peer_id_fkey" FOREIGN KEY (source_peer_id) REFERENCES peer_instances(id) ON DELETE CASCADE,
    CONSTRAINT "peer_connections_source_peer_id_target_peer_id_key" UNIQUE (source_peer_id, target_peer_id),
    CONSTRAINT "peer_connections_target_peer_id_fkey" FOREIGN KEY (target_peer_id) REFERENCES peer_instances(id) ON DELETE CASCADE
);

CREATE TABLE "peer_instance_identity" (
    "peer_instance_id" TEXT NOT NULL,
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "endpoint_url" TEXT NOT NULL CHECK (length("endpoint_url") <= 2048),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "peer_instance_identity_pkey" PRIMARY KEY (peer_instance_id)
);

CREATE TABLE "peer_instance_labels" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "peer_instance_id" TEXT NOT NULL,
    "label_key" TEXT NOT NULL CHECK (length("label_key") <= 128),
    "label_value" TEXT NOT NULL DEFAULT ('') CHECK (length("label_value") <= 256),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "peer_instance_labels_peer_instance_id_fkey" FOREIGN KEY (peer_instance_id) REFERENCES peer_instances(id) ON DELETE CASCADE,
    CONSTRAINT "peer_instance_labels_peer_instance_id_label_key_key" UNIQUE (peer_instance_id, label_key),
    CONSTRAINT "peer_instance_labels_pkey" PRIMARY KEY (id)
);

CREATE TABLE "peer_instances" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "endpoint_url" TEXT NOT NULL CHECK (length("endpoint_url") <= 2048),
    "status" TEXT NOT NULL DEFAULT ('offline') CHECK ("status" IN ('online','offline','syncing','degraded')),
    "region" TEXT CHECK (length("region") <= 100),
    "cache_size_bytes" INTEGER NOT NULL DEFAULT ('10737418240'),
    "cache_used_bytes" INTEGER NOT NULL DEFAULT (0),
    "last_heartbeat_at" TEXT,
    "last_sync_at" TEXT,
    "sync_filter" TEXT CHECK (("sync_filter" IS NULL OR json_valid("sync_filter"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "max_bandwidth_bps" INTEGER,
    "sync_window_start" TEXT,
    "sync_window_end" TEXT,
    "sync_window_timezone" TEXT DEFAULT ('UTC') CHECK (length("sync_window_timezone") <= 50),
    "concurrent_transfers_limit" INTEGER DEFAULT (4),
    "active_transfers" INTEGER NOT NULL DEFAULT (0),
    "backoff_until" TEXT,
    "consecutive_failures" INTEGER NOT NULL DEFAULT (0),
    "bytes_transferred_total" INTEGER NOT NULL DEFAULT (0),
    "transfer_failures_total" INTEGER NOT NULL DEFAULT (0),
    "api_key" TEXT NOT NULL DEFAULT ((gen_random_uuid())) CHECK (length("api_key") <= 255),
    "is_local" INTEGER NOT NULL DEFAULT (false) CHECK ("is_local" IN (0,1)),
    CONSTRAINT "peer_instances_name_key" UNIQUE (name),
    CONSTRAINT "peer_instances_pkey" PRIMARY KEY (id)
);

CREATE TABLE "peer_repo_subscriptions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "peer_instance_id" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "sync_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("sync_enabled" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "replication_schedule" TEXT CHECK (length("replication_schedule") <= 100),
    "last_replicated_at" TEXT,
    "replication_mode" TEXT NOT NULL DEFAULT ('push') CHECK ("replication_mode" IN ('push','pull','mirror','none')),
    "policy_id" TEXT,
    "replication_filter" TEXT CHECK (("replication_filter" IS NULL OR json_valid("replication_filter"))),
    CONSTRAINT "peer_repo_subscriptions_peer_instance_id_fkey" FOREIGN KEY (peer_instance_id) REFERENCES peer_instances(id) ON DELETE CASCADE,
    CONSTRAINT "peer_repo_subscriptions_peer_instance_id_repository_id_key" UNIQUE (peer_instance_id, repository_id),
    CONSTRAINT "peer_repo_subscriptions_pkey" PRIMARY KEY (id),
    CONSTRAINT "peer_repo_subscriptions_policy_id_fkey" FOREIGN KEY (policy_id) REFERENCES sync_policies(id) ON DELETE SET NULL,
    CONSTRAINT "peer_repo_subscriptions_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "permission_grants" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "role_id" TEXT NOT NULL,
    "repository_id" TEXT,
    "permission" TEXT NOT NULL CHECK ("permission" IN ('read','write','delete','admin')),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "fk_permission_grants_repository" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "permission_grants_pkey" PRIMARY KEY (id),
    CONSTRAINT "permission_grants_role_id_fkey" FOREIGN KEY (role_id) REFERENCES roles(id) ON DELETE CASCADE
);

CREATE TABLE "permissions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "principal_type" TEXT NOT NULL CHECK (length("principal_type") <= 50),
    "principal_id" TEXT NOT NULL,
    "target_type" TEXT NOT NULL CHECK (length("target_type") <= 50),
    "target_id" TEXT NOT NULL,
    "actions" TEXT NOT NULL DEFAULT ('[]') CHECK (("actions" IS NULL OR json_valid("actions"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "conditions" TEXT NOT NULL DEFAULT ('{}') CHECK (("conditions" IS NULL OR json_valid("conditions"))),
    CONSTRAINT "permissions_conditions_is_object" CHECK ((json_type(conditions) = 'object')),
    CONSTRAINT "permissions_pkey" PRIMARY KEY (id),
    CONSTRAINT "permissions_principal_type_principal_id_target_type_target__key" UNIQUE (principal_type, principal_id, target_type, target_id)
);

CREATE TABLE "plugin_config" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "plugin_id" TEXT NOT NULL,
    "key" TEXT NOT NULL CHECK (length("key") <= 255),
    "value" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "plugin_config_pkey" PRIMARY KEY (id),
    CONSTRAINT "plugin_config_plugin_id_fkey" FOREIGN KEY (plugin_id) REFERENCES plugins(id) ON DELETE CASCADE,
    CONSTRAINT "plugin_config_plugin_id_key_key" UNIQUE (plugin_id, key)
);

CREATE TABLE "plugin_events" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "plugin_id" TEXT NOT NULL,
    "event_type" TEXT NOT NULL CHECK (length("event_type") <= 100),
    "severity" TEXT NOT NULL DEFAULT ('info') CHECK (length("severity") <= 20),
    "message" TEXT NOT NULL,
    "details" TEXT CHECK (("details" IS NULL OR json_valid("details"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "plugin_events_pkey" PRIMARY KEY (id),
    CONSTRAINT "plugin_events_plugin_id_fkey" FOREIGN KEY (plugin_id) REFERENCES plugins(id) ON DELETE CASCADE
);

CREATE TABLE "plugin_hooks" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "plugin_id" TEXT NOT NULL,
    "hook_type" TEXT NOT NULL CHECK (length("hook_type") <= 100),
    "handler_name" TEXT NOT NULL CHECK (length("handler_name") <= 255),
    "priority" INTEGER NOT NULL DEFAULT (0),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "plugin_hooks_pkey" PRIMARY KEY (id),
    CONSTRAINT "plugin_hooks_plugin_id_fkey" FOREIGN KEY (plugin_id) REFERENCES plugins(id) ON DELETE CASCADE,
    CONSTRAINT "plugin_hooks_plugin_id_hook_type_handler_name_key" UNIQUE (plugin_id, hook_type, handler_name)
);

CREATE TABLE "plugins" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "version" TEXT NOT NULL CHECK (length("version") <= 50),
    "display_name" TEXT NOT NULL CHECK (length("display_name") <= 255),
    "description" TEXT,
    "author" TEXT CHECK (length("author") <= 255),
    "homepage" TEXT CHECK (length("homepage") <= 2048),
    "status" TEXT NOT NULL DEFAULT ('disabled') CHECK ("status" IN ('active','disabled','error')),
    "plugin_type" TEXT NOT NULL CHECK ("plugin_type" IN ('format_handler','storage_backend','authentication','authorization','webhook','custom')),
    "config" TEXT CHECK (("config" IS NULL OR json_valid("config"))),
    "config_schema" TEXT CHECK (("config_schema" IS NULL OR json_valid("config_schema"))),
    "installed_at" TEXT NOT NULL DEFAULT (clock_time()),
    "enabled_at" TEXT,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "source_type" TEXT NOT NULL DEFAULT ('core') CHECK ("source_type" IN ('core','wasm_git','wasm_zip','wasm_local')),
    "source_url" TEXT CHECK (length("source_url") <= 1000),
    "source_ref" TEXT CHECK (length("source_ref") <= 200),
    "wasm_path" TEXT CHECK (length("wasm_path") <= 500),
    "manifest" TEXT CHECK (("manifest" IS NULL OR json_valid("manifest"))),
    "capabilities" TEXT CHECK (("capabilities" IS NULL OR json_valid("capabilities"))),
    "resource_limits" TEXT CHECK (("resource_limits" IS NULL OR json_valid("resource_limits"))),
    "license" TEXT CHECK (length("license") <= 100),
    "error_message" TEXT,
    CONSTRAINT "plugins_name_key" UNIQUE (name),
    CONSTRAINT "plugins_pkey" PRIMARY KEY (id)
);

CREATE TABLE "projects" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "key" TEXT NOT NULL CHECK (length("key") <= 255),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "description" TEXT,
    "quota_bytes" INTEGER,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "projects_key_key" UNIQUE (key),
    CONSTRAINT "projects_pkey" PRIMARY KEY (id)
);

CREATE TABLE "promotion_approvals" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "source_repo_id" TEXT NOT NULL,
    "target_repo_id" TEXT NOT NULL,
    "requested_by" TEXT NOT NULL,
    "requested_at" TEXT NOT NULL DEFAULT (clock_time()),
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK (length("status") <= 20),
    "reviewed_by" TEXT,
    "reviewed_at" TEXT,
    "review_notes" TEXT,
    "policy_result" TEXT CHECK (("policy_result" IS NULL OR json_valid("policy_result"))),
    "skip_policy_check" INTEGER DEFAULT (false) CHECK ("skip_policy_check" IN (0,1)),
    "notes" TEXT,
    "consumed_at" TEXT,
    CONSTRAINT "promotion_approvals_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "promotion_approvals_pkey" PRIMARY KEY (id),
    CONSTRAINT "promotion_approvals_source_repo_id_fkey" FOREIGN KEY (source_repo_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "promotion_approvals_status_check" CHECK (((status) IN ('pending', 'approved', 'rejected'))),
    CONSTRAINT "promotion_approvals_target_repo_id_fkey" FOREIGN KEY (target_repo_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "promotion_history" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "source_repo_id" TEXT NOT NULL,
    "target_repo_id" TEXT NOT NULL,
    "promoted_by" TEXT,
    "policy_result" TEXT CHECK (("policy_result" IS NULL OR json_valid("policy_result"))),
    "notes" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "status" TEXT NOT NULL DEFAULT ('promoted') CHECK (length("status") <= 20),
    "rejection_reason" TEXT,
    CONSTRAINT "promotion_history_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "promotion_history_pkey" PRIMARY KEY (id),
    CONSTRAINT "promotion_history_promoted_by_fkey" FOREIGN KEY (promoted_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "promotion_history_source_repo_id_fkey" FOREIGN KEY (source_repo_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "promotion_history_status_check" CHECK (((status) IN ('promoted', 'rejected', 'pending_approval'))),
    CONSTRAINT "promotion_history_target_repo_id_fkey" FOREIGN KEY (target_repo_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "promotion_rules" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "source_repo_id" TEXT NOT NULL,
    "target_repo_id" TEXT NOT NULL,
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "max_cve_severity" TEXT CHECK (length("max_cve_severity") <= 20),
    "allowed_licenses" TEXT CHECK (("allowed_licenses" IS NULL OR json_valid("allowed_licenses"))),
    "require_signature" INTEGER NOT NULL DEFAULT (false) CHECK ("require_signature" IN (0,1)),
    "min_staging_hours" INTEGER,
    "max_artifact_age_days" INTEGER,
    "min_health_score" INTEGER,
    "auto_promote" INTEGER NOT NULL DEFAULT (true) CHECK ("auto_promote" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "accepted_grade_status" TEXT NOT NULL DEFAULT ('rated'),
    CONSTRAINT "ck_promotion_rules_accepted_grade_status" CHECK ((accepted_grade_status IN ('rated', 'incomplete', 'any'))),
    CONSTRAINT "promotion_rules_pkey" PRIMARY KEY (id),
    CONSTRAINT "promotion_rules_source_repo_id_fkey" FOREIGN KEY (source_repo_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "promotion_rules_target_repo_id_fkey" FOREIGN KEY (target_repo_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "proxy_cache_artifacts" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "path" TEXT NOT NULL,
    "storage_key" TEXT NOT NULL,
    "metadata_key" TEXT NOT NULL,
    "size_bytes" INTEGER NOT NULL,
    "checksum_sha256" TEXT,
    "content_type" TEXT,
    "upstream_url" TEXT,
    "cached_at" TEXT NOT NULL DEFAULT (clock_time()),
    "last_accessed_at" TEXT,
    "quarantine_until" TEXT,
    "quarantine_released_at" TEXT,
    CONSTRAINT "proxy_cache_artifacts_pkey" PRIMARY KEY (id),
    CONSTRAINT "proxy_cache_artifacts_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "uq_proxy_cache_repo_path" UNIQUE (repository_id, path)
);

CREATE TABLE "proxy_cache_seed_items" (
    "job_id" TEXT NOT NULL,
    "position" INTEGER NOT NULL,
    "path" TEXT NOT NULL,
    "state" TEXT NOT NULL DEFAULT ('pending'),
    "reason" TEXT,
    "http_status" INTEGER,
    "size_bytes" INTEGER,
    "checksum_sha256" TEXT,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "proxy_cache_seed_items_job_id_fkey" FOREIGN KEY (job_id) REFERENCES proxy_cache_seed_jobs(id) ON DELETE CASCADE,
    CONSTRAINT "proxy_cache_seed_items_pkey" PRIMARY KEY (job_id, "position"),
    CONSTRAINT "proxy_cache_seed_items_state_check" CHECK ((state IN ('pending', 'cached', 'already_cached', 'refused', 'failed')))
);

CREATE TABLE "proxy_cache_seed_jobs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "kind" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "concurrency" INTEGER NOT NULL,
    "max_total_bytes" INTEGER,
    "error_summary" TEXT,
    "attempts" INTEGER NOT NULL DEFAULT (0),
    "claimed_by" TEXT,
    "claim_token" TEXT,
    "claim_expires_at" TEXT,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "started_at" TEXT,
    "finished_at" TEXT,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "proxy_cache_seed_jobs_pkey" PRIMARY KEY (id),
    CONSTRAINT "proxy_cache_seed_jobs_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "proxy_cache_seed_jobs_status_check" CHECK ((status IN ('pending', 'running', 'completed', 'failed')))
);

CREATE TABLE "proxy_download_statistics" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "proxy_cache_id" TEXT,
    "user_id" TEXT,
    "ip_address" TEXT,
    "user_agent" TEXT,
    "downloaded_at" TEXT NOT NULL DEFAULT (clock_time()),
    "repository_id" TEXT,
    "path" TEXT,
    "checksum_sha256" TEXT,
    CONSTRAINT "proxy_download_statistics_pkey" PRIMARY KEY (id),
    CONSTRAINT "proxy_download_statistics_proxy_cache_id_fkey" FOREIGN KEY (proxy_cache_id) REFERENCES proxy_cache_artifacts(id) ON DELETE SET NULL,
    CONSTRAINT "proxy_download_statistics_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "proxy_download_statistics_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE SET NULL
);

CREATE TABLE "proxy_scan_findings" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "checksum_sha256" TEXT NOT NULL,
    "scan_type" TEXT NOT NULL,
    "cve_id" TEXT NOT NULL,
    "severity" TEXT NOT NULL,
    "package_name" TEXT,
    "package_version" TEXT,
    "fixed_version" TEXT,
    "title" TEXT,
    "recorded_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "proxy_scan_findings_pkey" PRIMARY KEY (id)
);

CREATE TABLE "proxy_scan_packages" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "checksum_sha256" TEXT NOT NULL,
    "scan_type" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "version" TEXT,
    "purl" TEXT,
    "license" TEXT,
    "recorded_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "proxy_scan_packages_pkey" PRIMARY KEY (id)
);

CREATE TABLE "proxy_scan_results" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "checksum_sha256" TEXT NOT NULL,
    "scan_type" TEXT NOT NULL,
    "verdict" TEXT NOT NULL,
    "findings_count" INTEGER NOT NULL DEFAULT (0),
    "critical_count" INTEGER NOT NULL DEFAULT (0),
    "high_count" INTEGER NOT NULL DEFAULT (0),
    "medium_count" INTEGER NOT NULL DEFAULT (0),
    "low_count" INTEGER NOT NULL DEFAULT (0),
    "max_severity" TEXT,
    "scanner_version" TEXT,
    "repository_id" TEXT,
    "scanned_at" TEXT NOT NULL DEFAULT (clock_time()),
    "scan_completeness" TEXT,
    "components_cataloged" INTEGER,
    "pin_identity" TEXT,
    CONSTRAINT "ck_proxy_scan_verdict" CHECK ((verdict IN ('clean', 'vulnerable', 'error'))),
    CONSTRAINT "proxy_scan_results_components_cataloged_check" CHECK ((components_cataloged >= 0)),
    CONSTRAINT "proxy_scan_results_pkey" PRIMARY KEY (id),
    CONSTRAINT "proxy_scan_results_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE SET NULL,
    CONSTRAINT "proxy_scan_results_scan_completeness_check" CHECK ((scan_completeness IN ('complete', 'partial', 'not_cataloged'))),
    CONSTRAINT "uq_proxy_scan" UNIQUE (checksum_sha256, scan_type)
);

CREATE TABLE "pypi_project_tracks" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "normalized_name" TEXT NOT NULL CHECK (length("normalized_name") <= 512),
    "tracks_url" TEXT NOT NULL,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "pypi_project_tracks_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "pypi_project_tracks_pkey" PRIMARY KEY (id),
    CONSTRAINT "pypi_project_tracks_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "pypi_project_tracks_repository_id_normalized_name_key" UNIQUE (repository_id, normalized_name)
);

CREATE TABLE "quality_check_issues" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "check_result_id" TEXT NOT NULL,
    "artifact_id" TEXT NOT NULL,
    "severity" TEXT NOT NULL CHECK (length("severity") <= 20),
    "category" TEXT NOT NULL CHECK (length("category") <= 100),
    "title" TEXT NOT NULL CHECK (length("title") <= 500),
    "description" TEXT,
    "location" TEXT CHECK (length("location") <= 500),
    "is_suppressed" INTEGER NOT NULL DEFAULT (false) CHECK ("is_suppressed" IN (0,1)),
    "suppressed_by" TEXT,
    "suppressed_reason" TEXT,
    "suppressed_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "quality_check_issues_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "quality_check_issues_check_result_id_fkey" FOREIGN KEY (check_result_id) REFERENCES quality_check_results(id) ON DELETE CASCADE,
    CONSTRAINT "quality_check_issues_pkey" PRIMARY KEY (id),
    CONSTRAINT "quality_check_issues_severity_check" CHECK (((severity) IN ('critical', 'high', 'medium', 'low', 'info'))),
    CONSTRAINT "quality_check_issues_suppressed_by_fkey" FOREIGN KEY (suppressed_by) REFERENCES users(id) ON DELETE SET NULL
);

CREATE TABLE "quality_check_results" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "check_type" TEXT NOT NULL CHECK (length("check_type") <= 50),
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK (length("status") <= 20),
    "score" INTEGER,
    "passed" INTEGER CHECK ("passed" IN (0,1)),
    "details" TEXT DEFAULT ('{}') CHECK (("details" IS NULL OR json_valid("details"))),
    "issues_count" INTEGER NOT NULL DEFAULT (0),
    "critical_count" INTEGER NOT NULL DEFAULT (0),
    "high_count" INTEGER NOT NULL DEFAULT (0),
    "medium_count" INTEGER NOT NULL DEFAULT (0),
    "low_count" INTEGER NOT NULL DEFAULT (0),
    "info_count" INTEGER NOT NULL DEFAULT (0),
    "checker_version" TEXT CHECK (length("checker_version") <= 50),
    "error_message" TEXT,
    "started_at" TEXT,
    "completed_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "quality_check_results_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "quality_check_results_pkey" PRIMARY KEY (id),
    CONSTRAINT "quality_check_results_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "quality_check_results_score_check" CHECK (((score >= 0) AND (score <= 100))),
    CONSTRAINT "quality_check_results_status_check" CHECK (((status) IN ('pending', 'running', 'completed', 'failed', 'skipped')))
);

CREATE TABLE "quality_gate_evaluations" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "quality_gate_id" TEXT NOT NULL,
    "passed" INTEGER NOT NULL CHECK ("passed" IN (0,1)),
    "action" TEXT NOT NULL CHECK (length("action") <= 20),
    "health_score" INTEGER,
    "details" TEXT DEFAULT ('{}') CHECK (("details" IS NULL OR json_valid("details"))),
    "evaluated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "quality_gate_evaluations_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "quality_gate_evaluations_pkey" PRIMARY KEY (id),
    CONSTRAINT "quality_gate_evaluations_quality_gate_id_fkey" FOREIGN KEY (quality_gate_id) REFERENCES quality_gates(id) ON DELETE CASCADE
);

CREATE TABLE "quality_gates" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT,
    "name" TEXT NOT NULL CHECK (length("name") <= 200),
    "description" TEXT,
    "min_health_score" INTEGER DEFAULT (0),
    "min_security_score" INTEGER,
    "min_quality_score" INTEGER,
    "min_metadata_score" INTEGER,
    "max_critical_issues" INTEGER DEFAULT (0),
    "max_high_issues" INTEGER,
    "max_medium_issues" INTEGER,
    "required_checks" TEXT DEFAULT ('[]') CHECK (("required_checks" IS NULL OR json_valid("required_checks"))),
    "enforce_on_promotion" INTEGER NOT NULL DEFAULT (true) CHECK ("enforce_on_promotion" IN (0,1)),
    "enforce_on_download" INTEGER NOT NULL DEFAULT (false) CHECK ("enforce_on_download" IN (0,1)),
    "action" TEXT NOT NULL DEFAULT ('warn') CHECK (length("action") <= 20),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "accepted_grade_status" TEXT NOT NULL DEFAULT ('rated'),
    CONSTRAINT "ck_quality_gates_accepted_grade_status" CHECK ((accepted_grade_status IN ('rated', 'incomplete', 'any'))),
    CONSTRAINT "quality_gates_action_check" CHECK (((action) IN ('allow', 'warn', 'block'))),
    CONSTRAINT "quality_gates_min_health_score_check" CHECK (((min_health_score >= 0) AND (min_health_score <= 100))),
    CONSTRAINT "quality_gates_min_metadata_score_check" CHECK (((min_metadata_score >= 0) AND (min_metadata_score <= 100))),
    CONSTRAINT "quality_gates_min_quality_score_check" CHECK (((min_quality_score >= 0) AND (min_quality_score <= 100))),
    CONSTRAINT "quality_gates_min_security_score_check" CHECK (((min_security_score >= 0) AND (min_security_score <= 100))),
    CONSTRAINT "quality_gates_pkey" PRIMARY KEY (id),
    CONSTRAINT "quality_gates_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "refresh_token_jti" (
    "jti" TEXT NOT NULL,
    "user_id" TEXT NOT NULL,
    "family_id" TEXT NOT NULL,
    "issued_at" TEXT NOT NULL DEFAULT (clock_time()),
    "expires_at" TEXT NOT NULL,
    "consumed_at" TEXT,
    "revoked_at" TEXT,
    "superseded_by" TEXT,
    CONSTRAINT "refresh_token_jti_pkey" PRIMARY KEY (jti),
    CONSTRAINT "refresh_token_jti_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "remote_instances" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "user_id" TEXT NOT NULL,
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "url" TEXT NOT NULL CHECK (length("url") <= 1024),
    "api_key_encrypted" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "remote_instances_pkey" PRIMARY KEY (id),
    CONSTRAINT "remote_instances_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
    CONSTRAINT "remote_instances_user_id_name_key" UNIQUE (user_id, name)
);

CREATE TABLE "repo_health_scores" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "health_score" INTEGER NOT NULL DEFAULT (100),
    "health_grade" TEXT NOT NULL DEFAULT ('A') CHECK (length("health_grade") <= 1),
    "avg_security_score" INTEGER,
    "avg_license_score" INTEGER,
    "avg_quality_score" INTEGER,
    "avg_metadata_score" INTEGER,
    "artifacts_evaluated" INTEGER NOT NULL DEFAULT (0),
    "artifacts_passing" INTEGER NOT NULL DEFAULT (0),
    "artifacts_failing" INTEGER NOT NULL DEFAULT (0),
    "last_evaluated_at" TEXT,
    "calculated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "repo_health_scores_health_grade_check" CHECK ((health_grade IN ('A', 'B', 'C', 'D', 'F'))),
    CONSTRAINT "repo_health_scores_health_score_check" CHECK (((health_score >= 0) AND (health_score <= 100))),
    CONSTRAINT "repo_health_scores_pkey" PRIMARY KEY (id),
    CONSTRAINT "repo_health_scores_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "repo_health_scores_repository_id_key" UNIQUE (repository_id)
);

CREATE TABLE "repo_security_scores" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "score" INTEGER NOT NULL DEFAULT (100),
    "grade" TEXT NOT NULL DEFAULT ('A') CHECK (length("grade") <= 1),
    "total_findings" INTEGER NOT NULL DEFAULT (0),
    "critical_count" INTEGER NOT NULL DEFAULT (0),
    "high_count" INTEGER NOT NULL DEFAULT (0),
    "medium_count" INTEGER NOT NULL DEFAULT (0),
    "low_count" INTEGER NOT NULL DEFAULT (0),
    "acknowledged_count" INTEGER NOT NULL DEFAULT (0),
    "last_scan_at" TEXT,
    "calculated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "has_failed_scan" INTEGER NOT NULL DEFAULT (false) CHECK ("has_failed_scan" IN (0,1)),
    "has_uncataloged_scan" INTEGER NOT NULL DEFAULT (false) CHECK ("has_uncataloged_scan" IN (0,1)),
    "grade_status" TEXT,
    "rated_grade" TEXT,
    "artifact_count" INTEGER,
    "scanned_count" INTEGER,
    "cataloged_count" INTEGER,
    "partial_count" INTEGER,
    "failed_count" INTEGER,
    "uncataloged_count" INTEGER,
    "status_calculated_at" TEXT,
    CONSTRAINT "ck_repo_security_scores_grade_status" CHECK (((grade_status IS NULL) OR (grade_status IN ('rated', 'incomplete', 'unrated')))),
    CONSTRAINT "ck_repo_security_scores_rated_grade" CHECK (((rated_grade IS NULL) OR (rated_grade IN ('A', 'B', 'C', 'D', 'F')))),
    CONSTRAINT "repo_security_scores_grade_check" CHECK ((grade IN ('A', 'B', 'C', 'D', 'F'))),
    CONSTRAINT "repo_security_scores_pkey" PRIMARY KEY (id),
    CONSTRAINT "repo_security_scores_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "repo_security_scores_repository_id_key" UNIQUE (repository_id),
    CONSTRAINT "repo_security_scores_score_check" CHECK (((score >= 0) AND (score <= 100)))
);

CREATE TABLE "repositories" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "key" TEXT NOT NULL CHECK (length("key") <= 255),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "description" TEXT,
    "format" TEXT NOT NULL CHECK ("format" IN ('maven','gradle','npm','pypi','nuget','go','rubygems','docker','helm','rpm','debian','conan','cargo','generic','podman','buildx','oras','wasm_oci','helm_oci','poetry','conda','yarn','bower','pnpm','chocolatey','powershell','terraform','opentofu','alpine','conda_native','composer','hex','cocoapods','swift','pub','sbt','chef','puppet','ansible','gitlfs','vscode','jetbrains','huggingface','mlmodel','cran','vagrant','opkg','p2','bazel','protobuf','incus','lxc','jupyter','github','mise','aqua','pacman','agentplugins','mcp')),
    "repo_type" TEXT NOT NULL CHECK ("repo_type" IN ('local','remote','virtual','staging')),
    "storage_backend" TEXT NOT NULL DEFAULT ('filesystem') CHECK (length("storage_backend") <= 50),
    "storage_path" TEXT NOT NULL CHECK (length("storage_path") <= 1024),
    "upstream_url" TEXT CHECK (length("upstream_url") <= 2048),
    "is_public" INTEGER NOT NULL DEFAULT (false) CHECK ("is_public" IN (0,1)),
    "quota_bytes" INTEGER,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "replication_priority" TEXT NOT NULL DEFAULT ('on_demand') CHECK ("replication_priority" IN ('immediate','scheduled','on_demand','local_only')),
    "require_approval" INTEGER DEFAULT (false) CHECK ("require_approval" IN (0,1)),
    "format_key" TEXT,
    "curation_enabled" INTEGER NOT NULL DEFAULT (false) CHECK ("curation_enabled" IN (0,1)),
    "curation_source_repo_id" TEXT,
    "curation_target_repo_id" TEXT,
    "curation_default_action" TEXT NOT NULL DEFAULT ('allow'),
    "curation_sync_interval_secs" INTEGER NOT NULL DEFAULT (3600),
    "curation_auto_fetch" INTEGER NOT NULL DEFAULT (false) CHECK ("curation_auto_fetch" IN (0,1)),
    "created_by" TEXT,
    "promotion_only" INTEGER NOT NULL DEFAULT (false) CHECK ("promotion_only" IN (0,1)),
    "age_gate_enabled" INTEGER NOT NULL DEFAULT (false) CHECK ("age_gate_enabled" IN (0,1)),
    "age_gate_min_age_days" INTEGER NOT NULL DEFAULT (7),
    "versioning_enabled" INTEGER NOT NULL DEFAULT (false) CHECK ("versioning_enabled" IN (0,1)),
    "project_id" TEXT,
    "trusted_gpg_key" TEXT,
    "curation_allow_unverified" INTEGER NOT NULL DEFAULT (false) CHECK ("curation_allow_unverified" IN (0,1)),
    "active_publication_id" TEXT,
    "curation_last_synced_at" TEXT,
    "age_gate_mode" TEXT NOT NULL DEFAULT ('upstream_publish_time'),
    "visibility" TEXT CHECK ("visibility" IN ('public','internal','private')),
    "age_gate_instance_locked" INTEGER NOT NULL DEFAULT (false) CHECK ("age_gate_instance_locked" IN (0,1)),
    "uncataloged_policy" TEXT NOT NULL DEFAULT ('fail'),
    CONSTRAINT "check_upstream_url" CHECK ((((repo_type = 'remote') AND (upstream_url IS NOT NULL)) OR (repo_type <> 'remote'))),
    CONSTRAINT "ck_repositories_uncataloged_policy" CHECK ((uncataloged_policy IN ('fail', 'warn'))),
    CONSTRAINT "repositories_active_publication_id_fkey" FOREIGN KEY (active_publication_id) REFERENCES repository_versions(id),
    CONSTRAINT "repositories_age_gate_min_age_days_check" CHECK (((age_gate_min_age_days >= 0) AND (age_gate_min_age_days <= 3650))),
    CONSTRAINT "repositories_age_gate_mode_check" CHECK ((age_gate_mode IN ('upstream_publish_time', 'first_seen'))),
    CONSTRAINT "repositories_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "repositories_curation_default_action_check" CHECK ((curation_default_action IN ('allow', 'review'))),
    CONSTRAINT "repositories_curation_source_repo_id_fkey" FOREIGN KEY (curation_source_repo_id) REFERENCES repositories(id) ON DELETE SET NULL,
    CONSTRAINT "repositories_curation_target_repo_id_fkey" FOREIGN KEY (curation_target_repo_id) REFERENCES repositories(id) ON DELETE SET NULL,
    CONSTRAINT "repositories_key_key" UNIQUE (key),
    CONSTRAINT "repositories_pkey" PRIMARY KEY (id),
    CONSTRAINT "repositories_project_id_fkey" FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE SET NULL
);

CREATE TABLE "repository_config" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "key" TEXT NOT NULL CHECK (length("key") <= 255),
    "value" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "repository_config_pkey" PRIMARY KEY (id),
    CONSTRAINT "repository_config_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "repository_config_repository_id_key_key" UNIQUE (repository_id, key)
);

CREATE TABLE "repository_delete_jobs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "repository_key" TEXT NOT NULL,
    "storage_backend" TEXT NOT NULL,
    "storage_path" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "phase" TEXT NOT NULL DEFAULT ('queued'),
    "total_items" INTEGER NOT NULL DEFAULT (0),
    "completed_items" INTEGER NOT NULL DEFAULT (0),
    "failed_items" INTEGER NOT NULL DEFAULT (0),
    "skipped_items" INTEGER NOT NULL DEFAULT (0),
    "total_bytes" INTEGER NOT NULL DEFAULT (0),
    "deleted_bytes" INTEGER NOT NULL DEFAULT (0),
    "oci_temp_keys" TEXT NOT NULL DEFAULT ('[]') CHECK (("oci_temp_keys" IS NULL OR json_valid("oci_temp_keys"))),
    "error_summary" TEXT,
    "attempts" INTEGER NOT NULL DEFAULT (0),
    "claimed_by" TEXT,
    "claim_token" TEXT,
    "claim_expires_at" TEXT,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "started_at" TEXT,
    "finished_at" TEXT,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "repository_delete_jobs_pkey" PRIMARY KEY (id),
    CONSTRAINT "repository_delete_jobs_status_check" CHECK ((status IN ('pending', 'running', 'completed', 'failed')))
);

CREATE TABLE "repository_labels" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "label_key" TEXT NOT NULL CHECK (length("label_key") <= 128),
    "label_value" TEXT NOT NULL DEFAULT ('') CHECK (length("label_value") <= 256),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "repository_labels_pkey" PRIMARY KEY (id),
    CONSTRAINT "repository_labels_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "repository_labels_repository_id_label_key_key" UNIQUE (repository_id, label_key)
);

CREATE TABLE "repository_metrics" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "snapshot_date" TEXT NOT NULL DEFAULT (CURRENT_DATE),
    "artifact_count" INTEGER NOT NULL DEFAULT (0),
    "storage_bytes" INTEGER NOT NULL DEFAULT (0),
    "download_count" INTEGER NOT NULL DEFAULT (0),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "repository_metrics_pkey" PRIMARY KEY (id),
    CONSTRAINT "repository_metrics_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "repository_metrics_repository_id_snapshot_date_key" UNIQUE (repository_id, snapshot_date)
);

CREATE TABLE "repository_path_storage_stats" (
    "repository_id" TEXT NOT NULL,
    "prefix" TEXT NOT NULL,
    "depth" INTEGER NOT NULL,
    "logical_bytes" INTEGER NOT NULL DEFAULT (0),
    "physical_bytes" INTEGER NOT NULL DEFAULT (0),
    "file_count" INTEGER NOT NULL DEFAULT (0),
    "blob_count" INTEGER NOT NULL DEFAULT (0),
    "unattributed_bytes" INTEGER NOT NULL DEFAULT (0),
    "computed_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "repository_path_storage_stats_pkey" PRIMARY KEY (repository_id, prefix),
    CONSTRAINT "repository_path_storage_stats_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "repository_signing_config" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "signing_key_id" TEXT,
    "sign_metadata" INTEGER NOT NULL DEFAULT (false) CHECK ("sign_metadata" IN (0,1)),
    "sign_packages" INTEGER NOT NULL DEFAULT (false) CHECK ("sign_packages" IN (0,1)),
    "require_signatures" INTEGER NOT NULL DEFAULT (false) CHECK ("require_signatures" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "repository_signing_config_pkey" PRIMARY KEY (id),
    CONSTRAINT "repository_signing_config_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "repository_signing_config_repository_id_key" UNIQUE (repository_id),
    CONSTRAINT "repository_signing_config_signing_key_id_fkey" FOREIGN KEY (signing_key_id) REFERENCES signing_keys(id)
);

CREATE TABLE "repository_storage_stats" (
    "repository_id" TEXT NOT NULL,
    "logical_bytes" INTEGER NOT NULL DEFAULT (0),
    "physical_bytes" INTEGER NOT NULL DEFAULT (0),
    "unique_bytes" INTEGER NOT NULL DEFAULT (0),
    "shared_bytes" INTEGER NOT NULL DEFAULT (0),
    "blob_count" INTEGER NOT NULL DEFAULT (0),
    "dedup_scope" TEXT NOT NULL,
    "computed_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "repository_storage_stats_pkey" PRIMARY KEY (repository_id),
    CONSTRAINT "repository_storage_stats_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "repository_usage_ledger" (
    "repository_id" TEXT NOT NULL,
    "hosted_bytes" INTEGER NOT NULL DEFAULT (0),
    "proxy_bytes" INTEGER NOT NULL DEFAULT (0),
    "oci_bytes" INTEGER NOT NULL DEFAULT (0),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "repository_usage_ledger_pkey" PRIMARY KEY (repository_id),
    CONSTRAINT "repository_usage_ledger_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "repository_version_packages" (
    "version_id" TEXT NOT NULL,
    "curation_package_id" TEXT NOT NULL,
    "frozen_checksum_sha256" TEXT NOT NULL,
    "frozen_upstream_path" TEXT NOT NULL,
    "frozen_filename" TEXT NOT NULL,
    CONSTRAINT "repository_version_packages_curation_package_id_fkey" FOREIGN KEY (curation_package_id) REFERENCES curation_packages(id) ON DELETE CASCADE,
    CONSTRAINT "repository_version_packages_pkey" PRIMARY KEY (version_id, curation_package_id),
    CONSTRAINT "repository_version_packages_version_id_fkey" FOREIGN KEY (version_id) REFERENCES repository_versions(id) ON DELETE CASCADE
);

CREATE TABLE "repository_versions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "version_number" INTEGER NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "created_by" TEXT,
    "package_count" INTEGER NOT NULL DEFAULT (0),
    "published_at" TEXT,
    "repomd_storage_key" TEXT,
    "storage_prefix" TEXT,
    "signature_storage_key" TEXT,
    CONSTRAINT "repository_versions_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "repository_versions_pkey" PRIMARY KEY (id),
    CONSTRAINT "repository_versions_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "repository_versions_repository_id_version_number_key" UNIQUE (repository_id, version_number)
);

CREATE TABLE "restore_jobs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "backup_job_id" TEXT,
    "source_path" TEXT NOT NULL CHECK (length("source_path") <= 2048),
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK ("status" IN ('pending','in_progress','completed','failed','cancelled')),
    "restore_metadata" INTEGER NOT NULL DEFAULT (true) CHECK ("restore_metadata" IN (0,1)),
    "restore_artifacts" INTEGER NOT NULL DEFAULT (true) CHECK ("restore_artifacts" IN (0,1)),
    "target_repositories" TEXT CHECK (("target_repositories" IS NULL OR json_valid("target_repositories"))),
    "files_restored" INTEGER,
    "started_at" TEXT,
    "completed_at" TEXT,
    "error_message" TEXT,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "restore_jobs_backup_job_id_fkey" FOREIGN KEY (backup_job_id) REFERENCES backup_jobs(id) ON DELETE SET NULL,
    CONSTRAINT "restore_jobs_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "restore_jobs_pkey" PRIMARY KEY (id)
);

CREATE TABLE "role_assignments" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "user_id" TEXT NOT NULL,
    "role_id" TEXT NOT NULL,
    "repository_id" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "fk_role_assignments_repository" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "role_assignments_pkey" PRIMARY KEY (id),
    CONSTRAINT "role_assignments_role_id_fkey" FOREIGN KEY (role_id) REFERENCES roles(id) ON DELETE CASCADE,
    CONSTRAINT "role_assignments_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
    CONSTRAINT "role_assignments_user_id_role_id_repository_id_key" UNIQUE (user_id, role_id, repository_id)
);

CREATE TABLE "roles" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "description" TEXT,
    "permissions" TEXT NOT NULL DEFAULT ('[]') CHECK (("permissions" IS NULL OR json_valid("permissions"))),
    "is_system" INTEGER NOT NULL DEFAULT (false) CHECK ("is_system" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "roles_name_key" UNIQUE (name),
    CONSTRAINT "roles_pkey" PRIMARY KEY (id)
);

CREATE TABLE "rpm_repodata_dirty" (
    "repository_id" TEXT NOT NULL,
    "root" TEXT NOT NULL,
    "marked_at" TEXT NOT NULL DEFAULT (clock_time())
);

CREATE TABLE "rpm_repodata_revisions" (
    "repository_id" TEXT NOT NULL,
    "root" TEXT NOT NULL,
    "revision" INTEGER NOT NULL,
    "storage_backend" TEXT NOT NULL,
    "storage_path" TEXT NOT NULL,
    CONSTRAINT "rpm_repodata_revisions_pkey" PRIMARY KEY (repository_id, root, revision),
    CONSTRAINT "rpm_repodata_revisions_repository_id_root_fkey" FOREIGN KEY (repository_id, root) REFERENCES rpm_repodata_roots(repository_id, root) ON DELETE CASCADE
);

CREATE TABLE "rpm_repodata_roots" (
    "repository_id" TEXT NOT NULL,
    "root" TEXT NOT NULL,
    "dirty_since" TEXT,
    "retry_at" TEXT,
    "next_revision" INTEGER NOT NULL DEFAULT (0),
    "built_revision" INTEGER,
    "previous_revision" INTEGER,
    "gc_floor" INTEGER NOT NULL DEFAULT (1),
    "built_count" INTEGER,
    "built_latest" TEXT,
    "built_at" TEXT,
    "built_repomd" BLOB,
    "built_sizes" TEXT CHECK (("built_sizes" IS NULL OR json_valid("built_sizes"))),
    "storage_backend" TEXT,
    "storage_path" TEXT,
    "last_error" TEXT,
    "built_from_at" TEXT,
    CONSTRAINT "rpm_repodata_roots_pkey" PRIMARY KEY (repository_id, root)
);

CREATE TABLE "runtime_clusters" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL,
    "display_name" TEXT NOT NULL,
    "provider" TEXT NOT NULL DEFAULT ('okd'),
    "api_url" TEXT NOT NULL DEFAULT (''),
    "region" TEXT NOT NULL DEFAULT ('eu-west'),
    "environment" TEXT NOT NULL DEFAULT ('prod'),
    "status" TEXT NOT NULL DEFAULT ('connected'),
    "agent_version" TEXT NOT NULL DEFAULT (''),
    "last_snapshot_at" TEXT,
    "created_by" TEXT NOT NULL DEFAULT ('system'),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "runtime_clusters_name_key" UNIQUE (name),
    CONSTRAINT "runtime_clusters_pkey" PRIMARY KEY (id)
);

CREATE TABLE "runtime_snapshots" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "cluster_id" TEXT NOT NULL,
    "workload_count" INTEGER NOT NULL DEFAULT (0),
    "verified_count" INTEGER NOT NULL DEFAULT (0),
    "unverified_count" INTEGER NOT NULL DEFAULT (0),
    "vulnerable_count" INTEGER NOT NULL DEFAULT (0),
    "captured_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "runtime_snapshots_cluster_id_fkey" FOREIGN KEY (cluster_id) REFERENCES runtime_clusters(id) ON DELETE CASCADE,
    CONSTRAINT "runtime_snapshots_pkey" PRIMARY KEY (id)
);

CREATE TABLE "runtime_workloads" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "cluster_id" TEXT NOT NULL,
    "namespace" TEXT NOT NULL,
    "workload_kind" TEXT NOT NULL DEFAULT ('Deployment'),
    "workload_name" TEXT NOT NULL,
    "pod_name" TEXT NOT NULL,
    "container_name" TEXT NOT NULL,
    "image_ref" TEXT NOT NULL,
    "image_digest" TEXT NOT NULL DEFAULT (''),
    "running_since" TEXT,
    "last_seen_at" TEXT NOT NULL DEFAULT (clock_time()),
    "matched_artifact_id" TEXT,
    "matched_repo_key" TEXT,
    "is_verified" INTEGER NOT NULL DEFAULT (false) CHECK ("is_verified" IN (0,1)),
    "vuln_summary" TEXT NOT NULL DEFAULT ('{"low": 0, "high": 0, "medium": 0, "critical": 0}') CHECK (("vuln_summary" IS NULL OR json_valid("vuln_summary"))),
    "governance_status" TEXT NOT NULL DEFAULT ('unknown'),
    CONSTRAINT "runtime_workloads_cluster_id_fkey" FOREIGN KEY (cluster_id) REFERENCES runtime_clusters(id) ON DELETE CASCADE,
    CONSTRAINT "runtime_workloads_cluster_id_namespace_pod_name_container_n_key" UNIQUE (cluster_id, namespace, pod_name, container_name),
    CONSTRAINT "runtime_workloads_pkey" PRIMARY KEY (id)
);

CREATE TABLE "saml_configs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "entity_id" TEXT NOT NULL CHECK (length("entity_id") <= 512),
    "sso_url" TEXT NOT NULL CHECK (length("sso_url") <= 2048),
    "slo_url" TEXT CHECK (length("slo_url") <= 2048),
    "certificate" TEXT NOT NULL,
    "name_id_format" TEXT NOT NULL DEFAULT ('urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress') CHECK (length("name_id_format") <= 255),
    "attribute_mapping" TEXT NOT NULL DEFAULT ('{}') CHECK (("attribute_mapping" IS NULL OR json_valid("attribute_mapping"))),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "sp_entity_id" TEXT NOT NULL DEFAULT ('artifact-keeper') CHECK (length("sp_entity_id") <= 512),
    "sign_requests" INTEGER NOT NULL DEFAULT (false) CHECK ("sign_requests" IN (0,1)),
    "require_signed_assertions" INTEGER NOT NULL DEFAULT (true) CHECK ("require_signed_assertions" IN (0,1)),
    "admin_group" TEXT CHECK (length("admin_group") <= 255),
    "use_absolute_acs_url" INTEGER NOT NULL DEFAULT (false) CHECK ("use_absolute_acs_url" IN (0,1)),
    "map_groups_to_groups" INTEGER NOT NULL DEFAULT (false) CHECK ("map_groups_to_groups" IN (0,1)),
    "slug" TEXT CHECK (length("slug") <= 64),
    CONSTRAINT "saml_configs_name_key" UNIQUE (name),
    CONSTRAINT "saml_configs_pkey" PRIMARY KEY (id),
    CONSTRAINT "saml_configs_slug_check" CHECK (((slug) REGEXP '^[a-z0-9][a-z0-9_-]*$')),
    CONSTRAINT "saml_configs_slug_key" UNIQUE (slug)
);

CREATE TABLE "sbom_components" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "sbom_id" TEXT NOT NULL,
    "name" TEXT NOT NULL CHECK (length("name") <= 500),
    "version" TEXT CHECK (length("version") <= 200),
    "purl" TEXT CHECK (length("purl") <= 1000),
    "cpe" TEXT CHECK (length("cpe") <= 500),
    "component_type" TEXT CHECK (length("component_type") <= 50),
    "licenses" TEXT DEFAULT ('[]') CHECK (("licenses" IS NULL OR json_valid("licenses"))),
    "sha256" TEXT CHECK (length("sha256") <= 64),
    "sha1" TEXT CHECK (length("sha1") <= 40),
    "md5" TEXT CHECK (length("md5") <= 32),
    "supplier" TEXT CHECK (length("supplier") <= 500),
    "author" TEXT CHECK (length("author") <= 500),
    "external_refs" TEXT DEFAULT ('[]') CHECK (("external_refs" IS NULL OR json_valid("external_refs"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "sbom_components_pkey" PRIMARY KEY (id),
    CONSTRAINT "sbom_components_sbom_id_fkey" FOREIGN KEY (sbom_id) REFERENCES sbom_documents(id) ON DELETE CASCADE
);

CREATE TABLE "sbom_documents" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "format" TEXT NOT NULL CHECK (length("format") <= 20),
    "format_version" TEXT NOT NULL CHECK (length("format_version") <= 20),
    "spec_version" TEXT CHECK (length("spec_version") <= 20),
    "content" TEXT NOT NULL CHECK (("content" IS NULL OR json_valid("content"))),
    "component_count" INTEGER NOT NULL DEFAULT (0),
    "dependency_count" INTEGER NOT NULL DEFAULT (0),
    "license_count" INTEGER NOT NULL DEFAULT (0),
    "licenses" TEXT DEFAULT ('[]') CHECK (("licenses" IS NULL OR json_valid("licenses"))),
    "content_hash" TEXT NOT NULL CHECK (length("content_hash") <= 64),
    "generator" TEXT CHECK (length("generator") <= 100),
    "generator_version" TEXT CHECK (length("generator_version") <= 50),
    "generated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "sbom_documents_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "sbom_documents_format_check" CHECK (((format) IN ('cyclonedx', 'spdx'))),
    CONSTRAINT "sbom_documents_pkey" PRIMARY KEY (id),
    CONSTRAINT "sbom_documents_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "scan_configs" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT NOT NULL,
    "scan_enabled" INTEGER NOT NULL DEFAULT (false) CHECK ("scan_enabled" IN (0,1)),
    "scan_on_upload" INTEGER NOT NULL DEFAULT (false) CHECK ("scan_on_upload" IN (0,1)),
    "scan_on_proxy" INTEGER NOT NULL DEFAULT (false) CHECK ("scan_on_proxy" IN (0,1)),
    "block_on_policy_violation" INTEGER NOT NULL DEFAULT (false) CHECK ("block_on_policy_violation" IN (0,1)),
    "severity_threshold" TEXT NOT NULL DEFAULT ('high') CHECK (length("severity_threshold") <= 20),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "proxy_scan_action" TEXT NOT NULL DEFAULT ('fail_open'),
    "proxy_scan_instance_locked" INTEGER NOT NULL DEFAULT (false) CHECK ("proxy_scan_instance_locked" IN (0,1)),
    CONSTRAINT "scan_configs_pkey" PRIMARY KEY (id),
    CONSTRAINT "scan_configs_proxy_scan_action_check" CHECK ((proxy_scan_action IN ('fail_open', 'fail_closed', 'record_only'))),
    CONSTRAINT "scan_configs_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "scan_configs_repository_id_key" UNIQUE (repository_id),
    CONSTRAINT "scan_configs_severity_threshold_check" CHECK (((severity_threshold) IN ('critical', 'high', 'medium', 'low', 'info')))
);

CREATE TABLE "scan_findings" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "scan_result_id" TEXT NOT NULL,
    "artifact_id" TEXT NOT NULL,
    "severity" TEXT NOT NULL CHECK (length("severity") <= 20),
    "title" TEXT NOT NULL,
    "description" TEXT,
    "cve_id" TEXT CHECK (length("cve_id") <= 30),
    "affected_component" TEXT,
    "affected_version" TEXT,
    "fixed_version" TEXT,
    "source" TEXT,
    "source_url" TEXT,
    "is_acknowledged" INTEGER NOT NULL DEFAULT (false) CHECK ("is_acknowledged" IN (0,1)),
    "acknowledged_by" TEXT,
    "acknowledged_reason" TEXT,
    "acknowledged_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "finding_class" TEXT NOT NULL DEFAULT ('vulnerability'),
    CONSTRAINT "scan_findings_acknowledged_by_fkey" FOREIGN KEY (acknowledged_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "scan_findings_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "scan_findings_finding_class_check" CHECK ((finding_class IN ('vulnerability', 'malicious', 'policy'))),
    CONSTRAINT "scan_findings_pkey" PRIMARY KEY (id),
    CONSTRAINT "scan_findings_scan_result_id_fkey" FOREIGN KEY (scan_result_id) REFERENCES scan_results(id) ON DELETE CASCADE,
    CONSTRAINT "scan_findings_severity_check" CHECK (((severity) IN ('critical', 'high', 'medium', 'low', 'info')))
);

CREATE TABLE "scan_packages" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "scan_result_id" TEXT NOT NULL,
    "artifact_id" TEXT NOT NULL,
    "name" TEXT NOT NULL,
    "version" TEXT,
    "purl" TEXT CHECK (length("purl") <= 2048),
    "license" TEXT,
    "source_target" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "scan_packages_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "scan_packages_pkey" PRIMARY KEY (id),
    CONSTRAINT "scan_packages_scan_result_artifact_fk" FOREIGN KEY (scan_result_id, artifact_id) REFERENCES scan_results(id, artifact_id) ON DELETE CASCADE,
    CONSTRAINT "scan_packages_scan_result_id_fkey" FOREIGN KEY (scan_result_id) REFERENCES scan_results(id) ON DELETE CASCADE
);

CREATE TABLE "scan_policies" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "repository_id" TEXT,
    "max_severity" TEXT NOT NULL DEFAULT ('critical') CHECK (length("max_severity") <= 20),
    "block_unscanned" INTEGER NOT NULL DEFAULT (true) CHECK ("block_unscanned" IN (0,1)),
    "block_on_fail" INTEGER NOT NULL DEFAULT (false) CHECK ("block_on_fail" IN (0,1)),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "min_staging_hours" INTEGER,
    "max_artifact_age_days" INTEGER,
    "require_signature" INTEGER NOT NULL DEFAULT (false) CHECK ("require_signature" IN (0,1)),
    "predicates" TEXT NOT NULL DEFAULT ('{}') CHECK (("predicates" IS NULL OR json_valid("predicates"))),
    "block_uncataloged" INTEGER NOT NULL DEFAULT (false) CHECK ("block_uncataloged" IN (0,1)),
    CONSTRAINT "scan_policies_max_severity_check" CHECK (((max_severity) IN ('critical', 'high', 'medium', 'low'))),
    CONSTRAINT "scan_policies_pkey" PRIMARY KEY (id),
    CONSTRAINT "scan_policies_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE
);

CREATE TABLE "scan_queue" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "kind" TEXT NOT NULL,
    "state" TEXT NOT NULL DEFAULT ('pending'),
    "priority" INTEGER NOT NULL DEFAULT (50),
    "repository_id" TEXT,
    "cache_path" TEXT,
    "digest" TEXT,
    "content_type" TEXT,
    "size_bytes" INTEGER,
    "expected_ecosystem" TEXT,
    "expected_name" TEXT,
    "expected_version" TEXT,
    "artifact_id" TEXT,
    "prepared" TEXT CHECK (("prepared" IS NULL OR json_valid("prepared"))),
    "bypass_dedup" INTEGER NOT NULL DEFAULT (false) CHECK ("bypass_dedup" IN (0,1)),
    "attempts" INTEGER NOT NULL DEFAULT (0),
    "max_attempts" INTEGER NOT NULL DEFAULT (3),
    "next_attempt_at" TEXT NOT NULL DEFAULT (clock_time()),
    "last_error" TEXT,
    "claimed_by" TEXT,
    "claim_token" TEXT,
    "claim_expires_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "requeue" INTEGER NOT NULL DEFAULT (false) CHECK ("requeue" IN (0,1)),
    CONSTRAINT "ck_scan_queue_expected_complete" CHECK ((((expected_ecosystem IS NULL) AND (expected_name IS NULL) AND (expected_version IS NULL)) OR ((expected_ecosystem IS NOT NULL) AND (expected_name IS NOT NULL) AND (expected_version IS NOT NULL)))),
    CONSTRAINT "ck_scan_queue_payload" CHECK ((((kind = 'proxy_file') AND (repository_id IS NOT NULL) AND (cache_path IS NOT NULL) AND (digest IS NOT NULL) AND (artifact_id IS NULL)) OR ((kind = 'hosted_artifact') AND (artifact_id IS NOT NULL) AND (prepared IS NOT NULL)) OR ((kind = 'hosted_upload') AND (artifact_id IS NOT NULL) AND (prepared IS NULL)) OR ((kind = 'hosted_image') AND (repository_id IS NOT NULL) AND (digest IS NOT NULL) AND (artifact_id IS NULL) AND (prepared IS NULL)) OR ((kind = 'rescan') AND (digest IS NOT NULL) AND (artifact_id IS NULL) AND (prepared IS NULL)))),
    CONSTRAINT "scan_queue_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "scan_queue_kind_check" CHECK ((kind IN ('proxy_file', 'hosted_artifact', 'hosted_upload', 'hosted_image', 'rescan'))),
    CONSTRAINT "scan_queue_pkey" PRIMARY KEY (id),
    CONSTRAINT "scan_queue_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "scan_queue_state_check" CHECK ((state IN ('pending', 'running', 'failed')))
);

CREATE TABLE "scan_rescan_ledger" (
    "digest" TEXT NOT NULL,
    "builds_key" TEXT NOT NULL,
    "enqueued_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "scan_rescan_ledger_pkey" PRIMARY KEY (digest, builds_key)
);

CREATE TABLE "scan_rescan_state" (
    "id" INTEGER NOT NULL DEFAULT (true) CHECK ("id" IN (0,1)),
    "exhausted_key" TEXT,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "scan_rescan_state_id_check" CHECK (id),
    CONSTRAINT "scan_rescan_state_pkey" PRIMARY KEY (id)
);

CREATE TABLE "scan_results" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "scan_type" TEXT NOT NULL CHECK (length("scan_type") <= 30),
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK (length("status") <= 20),
    "findings_count" INTEGER NOT NULL DEFAULT (0),
    "critical_count" INTEGER NOT NULL DEFAULT (0),
    "high_count" INTEGER NOT NULL DEFAULT (0),
    "medium_count" INTEGER NOT NULL DEFAULT (0),
    "low_count" INTEGER NOT NULL DEFAULT (0),
    "info_count" INTEGER NOT NULL DEFAULT (0),
    "scanner_version" TEXT,
    "error_message" TEXT,
    "started_at" TEXT,
    "completed_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "checksum_sha256" TEXT CHECK (length("checksum_sha256") <= 64),
    "source_scan_id" TEXT,
    "is_reused" INTEGER NOT NULL DEFAULT (false) CHECK ("is_reused" IN (0,1)),
    "inventory_status" TEXT NOT NULL DEFAULT ('complete'),
    "scan_completeness" TEXT NOT NULL DEFAULT ('complete') CHECK (length("scan_completeness") <= 20),
    "pin_identity" TEXT,
    "scan_completeness_reason" TEXT,
    "vuln_db_version" TEXT,
    "vuln_db_published_at" TEXT,
    "origin" TEXT NOT NULL DEFAULT ('local_scan'),
    CONSTRAINT "scan_results_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "scan_results_id_artifact_id_key" UNIQUE (id, artifact_id),
    CONSTRAINT "scan_results_inventory_status_check" CHECK ((inventory_status IN ('complete', 'partial', 'failed'))),
    CONSTRAINT "scan_results_origin_check" CHECK ((origin IN ('local_scan', 'imported'))),
    CONSTRAINT "scan_results_pkey" PRIMARY KEY (id),
    CONSTRAINT "scan_results_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "scan_results_scan_completeness_check" CHECK (((scan_completeness) IN ('complete', 'partial', 'not_cataloged'))),
    CONSTRAINT "scan_results_scan_type_check" CHECK (((scan_type) IN ('dependency', 'image', 'license', 'malware', 'filesystem', 'grype', 'openscap', 'incus', 'external', 'mcp_lint', 'model'))),
    CONSTRAINT "scan_results_source_scan_id_fkey" FOREIGN KEY (source_scan_id) REFERENCES scan_results(id) ON DELETE SET NULL,
    CONSTRAINT "scan_results_status_check" CHECK (((status) IN ('pending', 'running', 'completed', 'failed', 'not_applicable')))
);

CREATE TABLE "scan_vuln_db_builds" (
    "scan_type" TEXT NOT NULL,
    "built_at" TEXT NOT NULL,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "scan_vuln_db_builds_pkey" PRIMARY KEY (scan_type)
);

CREATE TABLE "scheduler_leases" (
    "job_name" TEXT NOT NULL,
    "owner_id" TEXT NOT NULL,
    "claim_token" TEXT NOT NULL,
    "lease_expires_at" TEXT NOT NULL,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "scheduler_leases_pkey" PRIMARY KEY (job_name)
);

CREATE TABLE "service_health_log" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "service_name" TEXT NOT NULL,
    "status" TEXT NOT NULL,
    "previous_status" TEXT,
    "message" TEXT,
    "response_time_ms" INTEGER,
    "checked_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "service_health_log_pkey" PRIMARY KEY (id),
    CONSTRAINT "service_health_log_status_check" CHECK ((status IN ('healthy', 'unhealthy', 'unavailable', 'degraded')))
);

CREATE TABLE "session_family_revocations" (
    "family_id" TEXT NOT NULL,
    "reason" TEXT NOT NULL,
    "revoked_at" TEXT NOT NULL DEFAULT (clock_time()),
    "expires_at" TEXT NOT NULL,
    CONSTRAINT "session_family_revocations_pkey" PRIMARY KEY (family_id),
    CONSTRAINT "session_family_revocations_reason_check" CHECK ((reason IN ('logout', 'refresh_replay')))
);

CREATE TABLE "signing_key_audit" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "signing_key_id" TEXT NOT NULL,
    "action" TEXT NOT NULL CHECK (length("action") <= 50),
    "performed_by" TEXT,
    "details" TEXT CHECK (("details" IS NULL OR json_valid("details"))),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "signing_key_audit_performed_by_fkey" FOREIGN KEY (performed_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "signing_key_audit_pkey" PRIMARY KEY (id),
    CONSTRAINT "signing_key_audit_signing_key_id_fkey" FOREIGN KEY (signing_key_id) REFERENCES signing_keys(id) ON DELETE CASCADE
);

CREATE TABLE "signing_key_trust_attestations" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "signing_key_id" TEXT NOT NULL,
    "issuer_name" TEXT CHECK (length("issuer_name") <= 255),
    "issuer_public_key_armored" TEXT NOT NULL,
    "issuer_fingerprint" TEXT NOT NULL CHECK (length("issuer_fingerprint") <= 64),
    "payload" TEXT NOT NULL,
    "signature_armored" TEXT NOT NULL,
    "signature_type" TEXT NOT NULL DEFAULT ('openpgp_detached') CHECK (length("signature_type") <= 32),
    "verification_status" TEXT NOT NULL DEFAULT ('signature_valid') CHECK (length("verification_status") <= 32),
    "verified_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "created_by" TEXT,
    CONSTRAINT "signing_key_trust_attestations_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "signing_key_trust_attestations_pkey" PRIMARY KEY (id),
    CONSTRAINT "signing_key_trust_attestations_signing_key_id_fkey" FOREIGN KEY (signing_key_id) REFERENCES signing_keys(id) ON DELETE CASCADE,
    CONSTRAINT "signing_key_trust_attestations_signing_key_id_key" UNIQUE (signing_key_id),
    CONSTRAINT "signing_key_trust_attestations_verification_status_check" CHECK (((verification_status) IN ('signature_valid', 'invalid', 'unverified')))
);

CREATE TABLE "signing_keys" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "repository_id" TEXT,
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "key_type" TEXT NOT NULL CHECK (length("key_type") <= 50),
    "fingerprint" TEXT CHECK (length("fingerprint") <= 64),
    "key_id" TEXT CHECK (length("key_id") <= 16),
    "public_key_pem" TEXT NOT NULL,
    "private_key_enc" BLOB NOT NULL,
    "algorithm" TEXT NOT NULL DEFAULT ('rsa4096') CHECK (length("algorithm") <= 50),
    "uid_name" TEXT CHECK (length("uid_name") <= 255),
    "uid_email" TEXT CHECK (length("uid_email") <= 255),
    "expires_at" TEXT,
    "is_active" INTEGER NOT NULL DEFAULT (true) CHECK ("is_active" IN (0,1)),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "created_by" TEXT,
    "rotated_from" TEXT,
    "last_used_at" TEXT,
    CONSTRAINT "signing_keys_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "signing_keys_key_type_check" CHECK (((key_type) IN ('gpg', 'rsa', 'ed25519'))),
    CONSTRAINT "signing_keys_pkey" PRIMARY KEY (id),
    CONSTRAINT "signing_keys_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "signing_keys_rotated_from_fkey" FOREIGN KEY (rotated_from) REFERENCES signing_keys(id)
);

CREATE TABLE "source_connections" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "url" TEXT NOT NULL CHECK (length("url") <= 512),
    "auth_type" TEXT NOT NULL CHECK (length("auth_type") <= 50),
    "credentials_enc" BLOB NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "created_by" TEXT,
    "verified_at" TEXT,
    "source_type" TEXT NOT NULL DEFAULT ('artifactory') CHECK (length("source_type") <= 50),
    CONSTRAINT "source_connections_auth_type_check" CHECK (((auth_type) IN ('api_token', 'basic_auth'))),
    CONSTRAINT "source_connections_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "source_connections_name_created_by_key" UNIQUE (name, created_by),
    CONSTRAINT "source_connections_pkey" PRIMARY KEY (id)
);

CREATE TABLE "sso_exchange_codes" (
    "code" TEXT NOT NULL CHECK (length("code") <= 64),
    "access_token" TEXT NOT NULL,
    "refresh_token" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "expires_at" TEXT NOT NULL DEFAULT (datetime_utc('+00:01:00')),
    CONSTRAINT "sso_exchange_codes_pkey" PRIMARY KEY (code)
);

CREATE TABLE "sso_sessions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "provider_type" TEXT NOT NULL CHECK (length("provider_type") <= 20),
    "provider_id" TEXT NOT NULL,
    "state" TEXT NOT NULL CHECK (length("state") <= 512),
    "nonce" TEXT CHECK (length("nonce") <= 512),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "expires_at" TEXT NOT NULL DEFAULT (datetime_utc('+00:10:00')),
    "pkce_code_verifier" TEXT CHECK (length("pkce_code_verifier") <= 128),
    CONSTRAINT "sso_sessions_pkey" PRIMARY KEY (id),
    CONSTRAINT "sso_sessions_state_key" UNIQUE (state)
);

CREATE TABLE "storage_metrics" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "snapshot_date" TEXT NOT NULL DEFAULT (CURRENT_DATE),
    "total_repositories" INTEGER NOT NULL DEFAULT (0),
    "total_artifacts" INTEGER NOT NULL DEFAULT (0),
    "total_storage_bytes" INTEGER NOT NULL DEFAULT (0),
    "total_downloads" INTEGER NOT NULL DEFAULT (0),
    "total_users" INTEGER NOT NULL DEFAULT (0),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "proxy_artifact_count" INTEGER NOT NULL DEFAULT (0),
    "proxy_storage_bytes" INTEGER NOT NULL DEFAULT (0),
    "proxy_download_count" INTEGER NOT NULL DEFAULT (0),
    CONSTRAINT "storage_metrics_pkey" PRIMARY KEY (id),
    CONSTRAINT "storage_metrics_snapshot_date_key" UNIQUE (snapshot_date)
);

CREATE TABLE "storage_scrub_findings" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "object_kind" TEXT NOT NULL,
    "object_id" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "storage_key" TEXT NOT NULL,
    "expected_sha256" TEXT NOT NULL,
    "actual_sha256" TEXT,
    "expected_size" INTEGER,
    "actual_size" INTEGER,
    "status" TEXT NOT NULL,
    "detail" TEXT,
    "detected_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "storage_scrub_findings_object_kind_check" CHECK ((object_kind IN ('artifact', 'oci_blob'))),
    CONSTRAINT "storage_scrub_findings_object_kind_object_id_key" UNIQUE (object_kind, object_id),
    CONSTRAINT "storage_scrub_findings_pkey" PRIMARY KEY (id),
    CONSTRAINT "storage_scrub_findings_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "storage_scrub_findings_status_check" CHECK ((status IN ('corrupt', 'missing', 'repaired')))
);

CREATE TABLE "storage_scrub_state" (
    "scope" TEXT NOT NULL,
    "artifact_cursor" TEXT,
    "oci_blob_cursor" TEXT,
    "last_run_at" TEXT,
    "last_cycle_completed_at" TEXT,
    CONSTRAINT "storage_scrub_state_pkey" PRIMARY KEY (scope)
);

CREATE TABLE "sync_policies" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "description" TEXT NOT NULL DEFAULT (''),
    "enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("enabled" IN (0,1)),
    "repo_selector" TEXT NOT NULL DEFAULT ('{}') CHECK (("repo_selector" IS NULL OR json_valid("repo_selector"))),
    "peer_selector" TEXT NOT NULL DEFAULT ('{}') CHECK (("peer_selector" IS NULL OR json_valid("peer_selector"))),
    "replication_mode" TEXT NOT NULL DEFAULT ('push') CHECK (length("replication_mode") <= 20),
    "priority" INTEGER NOT NULL DEFAULT (0),
    "artifact_filter" TEXT NOT NULL DEFAULT ('{}') CHECK (("artifact_filter" IS NULL OR json_valid("artifact_filter"))),
    "precedence" INTEGER NOT NULL DEFAULT (100),
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "sync_policies_name_key" UNIQUE (name),
    CONSTRAINT "sync_policies_pkey" PRIMARY KEY (id)
);

CREATE TABLE "sync_tasks" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "peer_instance_id" TEXT NOT NULL,
    "artifact_id" TEXT,
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK ("status" IN ('pending','in_progress','completed','failed','cancelled')),
    "priority" INTEGER NOT NULL DEFAULT (0),
    "bytes_transferred" INTEGER NOT NULL DEFAULT (0),
    "error_message" TEXT,
    "started_at" TEXT,
    "completed_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "task_type" TEXT NOT NULL DEFAULT ('push') CHECK (length("task_type") <= 10),
    "retry_count" INTEGER NOT NULL DEFAULT (0),
    "max_retries" INTEGER NOT NULL DEFAULT (3),
    "claimed_by" TEXT,
    "claim_token" TEXT,
    "claim_expires_at" TEXT,
    "target_repository_id" TEXT,
    "target_repository_key" TEXT,
    "target_path" TEXT,
    CONSTRAINT "sync_tasks_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE SET NULL,
    CONSTRAINT "sync_tasks_peer_artifact_type_key" UNIQUE (peer_instance_id, artifact_id, task_type),
    CONSTRAINT "sync_tasks_peer_instance_id_fkey" FOREIGN KEY (peer_instance_id) REFERENCES peer_instances(id) ON DELETE CASCADE,
    CONSTRAINT "sync_tasks_pkey" PRIMARY KEY (id)
);

CREATE TABLE "system_banners" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "title" TEXT NOT NULL CHECK (length("title") <= 200),
    "message" TEXT NOT NULL,
    "severity" TEXT NOT NULL DEFAULT ('info') CHECK (length("severity") <= 16),
    "target" TEXT NOT NULL DEFAULT ('all') CHECK (length("target") <= 8),
    "link_url" TEXT CHECK (length("link_url") <= 2048),
    "starts_at" TEXT,
    "ends_at" TEXT,
    "enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("enabled" IN (0,1)),
    "created_by" TEXT,
    "updated_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "system_banners_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "system_banners_pkey" PRIMARY KEY (id),
    CONSTRAINT "system_banners_severity_check" CHECK (((severity) IN ('info', 'warning', 'critical'))),
    CONSTRAINT "system_banners_target_check" CHECK (((target) IN ('all', 'ui', 'api'))),
    CONSTRAINT "system_banners_updated_by_fkey" FOREIGN KEY (updated_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "system_banners_window_order" CHECK (((starts_at IS NULL) OR (ends_at IS NULL) OR (ends_at > starts_at)))
);

CREATE TABLE "system_settings" (
    "key" TEXT NOT NULL CHECK (length("key") <= 255),
    "value" TEXT NOT NULL CHECK (("value" IS NULL OR json_valid("value"))),
    "description" TEXT,
    "is_sensitive" INTEGER NOT NULL DEFAULT (false) CHECK ("is_sensitive" IN (0,1)),
    "updated_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "system_settings_pkey" PRIMARY KEY (key),
    CONSTRAINT "system_settings_updated_by_fkey" FOREIGN KEY (updated_by) REFERENCES users(id) ON DELETE SET NULL
);

CREATE TABLE "telemetry_settings" (
    "key" TEXT NOT NULL,
    "value" TEXT NOT NULL DEFAULT ('false') CHECK (("value" IS NULL OR json_valid("value"))),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "telemetry_settings_pkey" PRIMARY KEY (key)
);

CREATE TABLE "totp_pending_jti" (
    "jti" TEXT NOT NULL,
    "user_id" TEXT NOT NULL,
    "consumed_at" TEXT NOT NULL DEFAULT (clock_time()),
    "expires_at" TEXT NOT NULL,
    CONSTRAINT "totp_pending_jti_pkey" PRIMARY KEY (jti),
    CONSTRAINT "totp_pending_jti_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "transfer_chunks" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "session_id" TEXT NOT NULL,
    "chunk_index" INTEGER NOT NULL,
    "byte_offset" INTEGER NOT NULL,
    "byte_length" INTEGER NOT NULL,
    "checksum" TEXT NOT NULL CHECK (length("checksum") <= 128),
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK ("status" IN ('pending','in_progress','completed','failed','cancelled')),
    "source_peer_id" TEXT,
    "attempts" INTEGER NOT NULL DEFAULT (0),
    "last_error" TEXT,
    "downloaded_at" TEXT,
    CONSTRAINT "transfer_chunks_pkey" PRIMARY KEY (id),
    CONSTRAINT "transfer_chunks_session_id_chunk_index_key" UNIQUE (session_id, chunk_index),
    CONSTRAINT "transfer_chunks_session_id_fkey" FOREIGN KEY (session_id) REFERENCES transfer_sessions(id) ON DELETE CASCADE,
    CONSTRAINT "transfer_chunks_source_peer_id_fkey" FOREIGN KEY (source_peer_id) REFERENCES peer_instances(id) ON DELETE SET NULL
);

CREATE TABLE "transfer_quota_usage" (
    "period_start" TEXT NOT NULL,
    "bytes" INTEGER NOT NULL DEFAULT (0),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "transfer_quota_usage_bytes_check" CHECK ((bytes >= 0)),
    CONSTRAINT "transfer_quota_usage_pkey" PRIMARY KEY (period_start)
);

CREATE TABLE "transfer_sessions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "artifact_id" TEXT NOT NULL,
    "requesting_peer_id" TEXT NOT NULL,
    "total_size" INTEGER NOT NULL,
    "chunk_size" INTEGER NOT NULL DEFAULT (1048576),
    "total_chunks" INTEGER NOT NULL,
    "completed_chunks" INTEGER NOT NULL DEFAULT (0),
    "checksum_algo" TEXT NOT NULL DEFAULT ('sha256') CHECK (length("checksum_algo") <= 20),
    "artifact_checksum" TEXT NOT NULL CHECK (length("artifact_checksum") <= 128),
    "status" TEXT NOT NULL DEFAULT ('pending') CHECK ("status" IN ('pending','in_progress','completed','failed','cancelled')),
    "error_message" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "started_at" TEXT,
    "completed_at" TEXT,
    CONSTRAINT "transfer_sessions_artifact_id_fkey" FOREIGN KEY (artifact_id) REFERENCES artifacts(id) ON DELETE CASCADE,
    CONSTRAINT "transfer_sessions_artifact_id_requesting_peer_id_key" UNIQUE (artifact_id, requesting_peer_id),
    CONSTRAINT "transfer_sessions_pkey" PRIMARY KEY (id),
    CONSTRAINT "transfer_sessions_requesting_peer_id_fkey" FOREIGN KEY (requesting_peer_id) REFERENCES peer_instances(id) ON DELETE CASCADE
);

CREATE TABLE "upload_chunks" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "session_id" TEXT NOT NULL,
    "chunk_index" INTEGER NOT NULL,
    "byte_offset" INTEGER NOT NULL,
    "byte_length" INTEGER NOT NULL,
    "checksum_sha256" TEXT CHECK (length("checksum_sha256") <= 128),
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "completed_at" TEXT,
    "claimed_at" TEXT,
    CONSTRAINT "upload_chunks_pkey" PRIMARY KEY (id),
    CONSTRAINT "upload_chunks_session_id_chunk_index_key" UNIQUE (session_id, chunk_index),
    CONSTRAINT "upload_chunks_session_id_fkey" FOREIGN KEY (session_id) REFERENCES upload_sessions(id) ON DELETE CASCADE,
    CONSTRAINT "upload_chunks_status_check" CHECK ((status IN ('pending', 'uploading', 'completed', 'failed')))
);

CREATE TABLE "upload_sessions" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "user_id" TEXT NOT NULL,
    "repository_id" TEXT NOT NULL,
    "repository_key" TEXT NOT NULL,
    "artifact_path" TEXT NOT NULL,
    "content_type" TEXT DEFAULT ('application/octet-stream'),
    "total_size" INTEGER NOT NULL,
    "chunk_size" INTEGER NOT NULL DEFAULT (8388608),
    "total_chunks" INTEGER NOT NULL,
    "completed_chunks" INTEGER NOT NULL DEFAULT (0),
    "bytes_received" INTEGER NOT NULL DEFAULT (0),
    "checksum_sha256" TEXT NOT NULL CHECK (length("checksum_sha256") <= 128),
    "temp_file_path" TEXT NOT NULL,
    "status" TEXT NOT NULL DEFAULT ('pending'),
    "error_message" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "expires_at" TEXT NOT NULL DEFAULT (datetime_utc('+24:00:00')),
    "artifact_name" TEXT,
    "artifact_version" TEXT,
    "artifact_metadata_format" TEXT,
    "artifact_metadata" TEXT CHECK (("artifact_metadata" IS NULL OR json_valid("artifact_metadata"))),
    "artifact_metadata_properties" TEXT CHECK (("artifact_metadata_properties" IS NULL OR json_valid("artifact_metadata_properties"))),
    "package_description" TEXT,
    "package_metadata" TEXT CHECK (("package_metadata" IS NULL OR json_valid("package_metadata"))),
    "is_replication" INTEGER NOT NULL DEFAULT (false) CHECK ("is_replication" IN (0,1)),
    "state_token" TEXT,
    "committing_expires_at" TEXT,
    "staged_in_storage" INTEGER NOT NULL DEFAULT (false) CHECK ("staged_in_storage" IN (0,1)),
    "staging_purged_at" TEXT,
    "staging_storage_backend" TEXT,
    "staging_storage_path" TEXT,
    CONSTRAINT "upload_sessions_pkey" PRIMARY KEY (id),
    CONSTRAINT "upload_sessions_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "upload_sessions_status_check" CHECK ((status IN ('pending', 'in_progress', 'committing', 'completed', 'failed', 'cancelled'))),
    CONSTRAINT "upload_sessions_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "upload_staging_orphans" (
    "session_id" TEXT NOT NULL,
    "total_chunks" INTEGER NOT NULL,
    "storage_backend" TEXT NOT NULL,
    "storage_path" TEXT NOT NULL,
    "attempts" INTEGER NOT NULL DEFAULT (0),
    "last_error" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "upload_staging_orphans_pkey" PRIMARY KEY (session_id)
);

CREATE TABLE "upstream_feed_state" (
    "feed_key" TEXT NOT NULL,
    "last_seq" TEXT NOT NULL,
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "upstream_feed_state_pkey" PRIMARY KEY (feed_key)
);

CREATE TABLE "user_group_members" (
    "user_id" TEXT NOT NULL,
    "group_id" TEXT NOT NULL,
    "joined_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "user_group_members_group_id_fkey" FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE,
    CONSTRAINT "user_group_members_pkey" PRIMARY KEY (user_id, group_id),
    CONSTRAINT "user_group_members_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);

CREATE TABLE "user_roles" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "user_id" TEXT NOT NULL,
    "role_id" TEXT NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "user_roles_pkey" PRIMARY KEY (id),
    CONSTRAINT "user_roles_role_id_fkey" FOREIGN KEY (role_id) REFERENCES roles(id) ON DELETE CASCADE,
    CONSTRAINT "user_roles_user_id_fkey" FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
    CONSTRAINT "user_roles_user_id_role_id_key" UNIQUE (user_id, role_id)
);

CREATE TABLE "users" (
    "migration_metadata" TEXT CHECK (migration_metadata IS NULL OR json_valid(migration_metadata)),
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "username" TEXT NOT NULL CHECK (length("username") <= 255),
    "email" TEXT NOT NULL CHECK (length("email") <= 255),
    "password_hash" TEXT CHECK (length("password_hash") <= 255),
    "auth_provider" TEXT NOT NULL DEFAULT ('local') CHECK ("auth_provider" IN ('local','ldap','saml','oidc','ci')),
    "external_id" TEXT CHECK (length("external_id") <= 512),
    "display_name" TEXT CHECK (length("display_name") <= 255),
    "is_active" INTEGER NOT NULL DEFAULT (true) CHECK ("is_active" IN (0,1)),
    "is_admin" INTEGER NOT NULL DEFAULT (false) CHECK ("is_admin" IN (0,1)),
    "last_login_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "must_change_password" INTEGER NOT NULL DEFAULT (false) CHECK ("must_change_password" IN (0,1)),
    "totp_secret" TEXT,
    "totp_enabled" INTEGER NOT NULL DEFAULT (false) CHECK ("totp_enabled" IN (0,1)),
    "totp_backup_codes" TEXT,
    "totp_verified_at" TEXT,
    "is_service_account" INTEGER NOT NULL DEFAULT (false) CHECK ("is_service_account" IN (0,1)),
    "failed_login_attempts" INTEGER NOT NULL DEFAULT (0),
    "locked_until" TEXT,
    "last_failed_login_at" TEXT,
    "password_changed_at" TEXT NOT NULL DEFAULT (clock_time()),
    "privileges_changed_at" TEXT NOT NULL DEFAULT (clock_time()),
    "ldap_provider_id" TEXT,
    "auth_provider_id" TEXT,
    CONSTRAINT "users_email_key" UNIQUE (email),
    CONSTRAINT "users_ldap_provider_id_fkey" FOREIGN KEY (ldap_provider_id) REFERENCES ldap_configs(id) ON DELETE SET NULL,
    CONSTRAINT "users_pkey" PRIMARY KEY (id),
    CONSTRAINT "users_username_key" UNIQUE (username)
);

CREATE TABLE "virtual_repo_members" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "virtual_repo_id" TEXT NOT NULL,
    "member_repo_id" TEXT NOT NULL,
    "priority" INTEGER NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    CONSTRAINT "virtual_repo_members_member_repo_id_fkey" FOREIGN KEY (member_repo_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "virtual_repo_members_pkey" PRIMARY KEY (id),
    CONSTRAINT "virtual_repo_members_virtual_repo_id_fkey" FOREIGN KEY (virtual_repo_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "virtual_repo_members_virtual_repo_id_member_repo_id_key" UNIQUE (virtual_repo_id, member_repo_id)
);

CREATE TABLE "webhook_deliveries" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "webhook_id" TEXT NOT NULL,
    "event" TEXT NOT NULL CHECK (length("event") <= 100),
    "payload" TEXT NOT NULL CHECK (("payload" IS NULL OR json_valid("payload"))),
    "response_status" INTEGER,
    "response_body" TEXT,
    "success" INTEGER NOT NULL DEFAULT (false) CHECK ("success" IN (0,1)),
    "attempts" INTEGER NOT NULL DEFAULT (1),
    "delivered_at" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "next_retry_at" TEXT,
    "max_attempts" INTEGER NOT NULL DEFAULT (12),
    "claimed_by" TEXT,
    "claim_token" TEXT,
    "claim_expires_at" TEXT,
    CONSTRAINT "webhook_deliveries_pkey" PRIMARY KEY (id),
    CONSTRAINT "webhook_deliveries_webhook_id_fkey" FOREIGN KEY (webhook_id) REFERENCES webhooks(id) ON DELETE CASCADE
);

CREATE TABLE "webhook_signing_keys" (
    "kid" TEXT NOT NULL,
    "algorithm" TEXT NOT NULL DEFAULT ('EdDSA'),
    "public_key" BLOB NOT NULL,
    "private_key_encrypted" BLOB NOT NULL,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "retired_at" TEXT,
    CONSTRAINT "webhook_signing_keys_algorithm_check" CHECK ((algorithm = 'EdDSA')),
    CONSTRAINT "webhook_signing_keys_pkey" PRIMARY KEY (kid),
    CONSTRAINT "webhook_signing_keys_public_key_check" CHECK ((octet_length(public_key) = 32))
);

CREATE TABLE "webhooks" (
    "id" TEXT NOT NULL DEFAULT (gen_random_uuid()),
    "name" TEXT NOT NULL CHECK (length("name") <= 255),
    "url" TEXT NOT NULL CHECK (length("url") <= 2048),
    "secret_hash" TEXT CHECK (length("secret_hash") <= 255),
    "events" TEXT NOT NULL CHECK (("events" IS NULL OR json_valid("events"))),
    "is_enabled" INTEGER NOT NULL DEFAULT (true) CHECK ("is_enabled" IN (0,1)),
    "repository_id" TEXT,
    "headers" TEXT CHECK (("headers" IS NULL OR json_valid("headers"))),
    "retry_count" INTEGER NOT NULL DEFAULT (3),
    "timeout_seconds" INTEGER NOT NULL DEFAULT (30),
    "consecutive_failures" INTEGER NOT NULL DEFAULT (0),
    "last_triggered_at" TEXT,
    "created_by" TEXT,
    "created_at" TEXT NOT NULL DEFAULT (clock_time()),
    "updated_at" TEXT NOT NULL DEFAULT (clock_time()),
    "payload_template" TEXT NOT NULL DEFAULT ('generic') CHECK (length("payload_template") <= 50),
    "secret_encrypted" BLOB,
    "secret_digest" TEXT,
    "secret_rotation_started_at" TEXT,
    "secret_previous_encrypted" BLOB,
    "secret_previous_expires_at" TEXT,
    "event_schema_version" TEXT NOT NULL DEFAULT ('2026-04-01'),
    "disabled_reason" TEXT,
    "signing_mode" TEXT NOT NULL DEFAULT ('hmac'),
    CONSTRAINT "webhooks_created_by_fkey" FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL,
    CONSTRAINT "webhooks_pkey" PRIMARY KEY (id),
    CONSTRAINT "webhooks_repository_id_fkey" FOREIGN KEY (repository_id) REFERENCES repositories(id) ON DELETE CASCADE,
    CONSTRAINT "webhooks_signing_mode_check" CHECK ((signing_mode IN ('hmac', 'asymmetric', 'both')))
);

CREATE UNIQUE INDEX compat_access_tokens_refresh_hash_idx ON compat_access_tokens (refresh_hash) WHERE (refresh_hash IS NOT NULL);

CREATE INDEX compat_migration_jobs_repo ON compat_migration_jobs (package_type, repo_key, created_at DESC);

CREATE INDEX compat_wk_executions_worker ON compat_wk_executions (worker_key, start_ms DESC);

CREATE INDEX compat_wk_workers_action ON compat_wk_workers (action);

CREATE INDEX conda_repodata_patch_generations_repo_subdir_idx ON conda_repodata_patch_generations (repository_id, subdir, first_seen_at DESC);

CREATE INDEX conda_repodata_revisions_subdir ON conda_repodata_revisions (repository_id, subdir, id DESC);

CREATE INDEX conda_shard_index_address ON conda_shard_index (repository_id, subdir, shard_hash) WHERE (shard_hash IS NOT NULL);

CREATE INDEX idx_advisory_deltas_pending ON advisory_deltas (id) WHERE (processed_at IS NULL);

CREATE INDEX idx_age_gate_reviews_pending ON age_gate_reviews (repository_id, status) WHERE (status = 'pending');

CREATE INDEX idx_age_gate_reviews_repo_status ON age_gate_reviews (repository_id, status);

CREATE INDEX idx_ahs_health_grade ON artifact_health_scores (health_grade);

CREATE INDEX idx_ahs_health_score ON artifact_health_scores (health_score);

CREATE INDEX idx_api_token_repos_repo ON api_token_repositories (repo_id);

CREATE INDEX idx_api_tokens_prefix ON api_tokens (token_prefix);

CREATE INDEX idx_api_tokens_revoked ON api_tokens (revoked_at) WHERE (revoked_at IS NOT NULL);

CREATE INDEX idx_api_tokens_user ON api_tokens (user_id);

CREATE INDEX idx_artifact_labels_artifact ON artifact_labels (artifact_id);

CREATE INDEX idx_artifact_labels_key_value ON artifact_labels (label_key, label_value);

CREATE INDEX idx_artifact_metadata_maven_gav ON artifact_metadata (((metadata ->> 'groupId')), ((metadata ->> 'artifactId'))) WHERE ((format) = 'maven');

CREATE INDEX idx_artifact_versions_repo_path_rev ON artifact_versions (repository_id, path, revision DESC);

CREATE INDEX idx_artifacts_checksum ON artifacts (checksum_sha256);

CREATE INDEX idx_artifacts_checksum_md5 ON artifacts (checksum_md5) WHERE (checksum_md5 IS NOT NULL);

CREATE INDEX idx_artifacts_checksum_sha1 ON artifacts (checksum_sha1) WHERE (checksum_sha1 IS NOT NULL);

CREATE INDEX idx_artifacts_origin_upstream_url ON artifacts (((origin ->> 'upstream_url'))) WHERE (is_deleted = false);

CREATE INDEX idx_artifacts_quarantine ON artifacts (quarantine_status) WHERE (quarantine_status IS NOT NULL);

CREATE INDEX idx_artifacts_quarantine_until ON artifacts (quarantine_until) WHERE (((quarantine_status) = 'quarantined') AND (quarantine_until IS NOT NULL));


CREATE INDEX idx_artifacts_repo_lower_name ON artifacts (repository_id, lower((name))) WHERE (is_deleted = false);

CREATE INDEX idx_artifacts_repo_name_version ON artifacts (repository_id, name, version);

CREATE INDEX idx_artifacts_repo_path ON artifacts (repository_id, path);

CREATE INDEX idx_artifacts_storage_key ON artifacts (storage_key);

CREATE INDEX idx_audit_log_correlation ON audit_log (correlation_id);

CREATE INDEX idx_audit_log_created_at ON audit_log (created_at);

CREATE INDEX idx_audit_log_resource ON audit_log (resource_type, resource_id, created_at);

CREATE INDEX idx_audit_log_user ON audit_log (user_id, created_at);

CREATE INDEX idx_backup_jobs_status ON backup_jobs (status, created_at);

CREATE INDEX idx_backup_schedule_runs_reclaim ON backup_schedule_runs (claim_expires_at) WHERE (status = 'running');

CREATE INDEX idx_backup_schedule_runs_schedule ON backup_schedule_runs (schedule_id, started_at DESC);

CREATE INDEX idx_backup_schedules_next ON backup_schedules (is_enabled, next_run_at);

CREATE INDEX idx_backups_status ON backups (status, created_at);

CREATE INDEX idx_backups_type ON backups (backup_type);

CREATE INDEX idx_build_artifacts_build_id ON build_artifacts (build_id);

CREATE INDEX idx_builds_build_number ON builds (build_number DESC);

CREATE INDEX idx_builds_created_at ON builds (created_at DESC);

CREATE INDEX idx_builds_status ON builds (status);

CREATE INDEX idx_bundle_items_artifact_id ON bundle_items (artifact_id) WHERE (artifact_id IS NOT NULL);

CREATE INDEX idx_bundle_items_job_status ON bundle_items (job_id, status);

CREATE INDEX idx_bundle_jobs_created_at ON bundle_jobs (created_at DESC);

CREATE INDEX idx_bundle_jobs_direction_status ON bundle_jobs (direction, status);

CREATE INDEX idx_bundle_scan_evidence_sha ON bundle_scan_evidence (artifact_sha256);

CREATE INDEX idx_chunk_availability_artifact ON chunk_availability (artifact_id) WHERE (available_chunks > 0);

CREATE INDEX idx_chunk_availability_peer ON chunk_availability (peer_instance_id);

CREATE INDEX idx_ci_oidc_mappings_provider_priority ON ci_oidc_identity_mappings (provider_id, priority);

CREATE INDEX idx_ci_oidc_providers_enabled ON ci_oidc_providers (is_enabled);

CREATE INDEX idx_ci_oidc_providers_issuer ON ci_oidc_providers (issuer_url);

CREATE INDEX idx_ci_oidc_rekey_log_user ON ci_oidc_service_account_rekey_log (user_id);

CREATE INDEX idx_compat_access_tokens_reference ON compat_access_tokens (reference_token_id) WHERE (reference_token_id IS NOT NULL);

CREATE INDEX idx_compat_access_tokens_user ON compat_access_tokens (user_id) WHERE (revoked_at IS NULL);

CREATE INDEX idx_compat_ax_project_members_group ON compat_ax_project_members (group_id);

CREATE INDEX idx_compat_ax_project_members_user ON compat_ax_project_members (user_id);

CREATE INDEX idx_compat_ax_repo_shares_target ON compat_ax_repo_shares (target_project_id);

CREATE INDEX idx_compat_build_info_number ON compat_build_info (name, number, started DESC);

CREATE INDEX idx_compat_build_info_started ON compat_build_info (name, started DESC, created_at DESC);

CREATE INDEX idx_compat_cu_policies_item_type ON compat_cu_policies (item_type);

CREATE INDEX idx_compat_cu_runs_policy ON compat_cu_runs (policy_key, trigger_id DESC);

CREATE INDEX idx_compat_cu_runs_started ON compat_cu_runs (started_at);

CREATE INDEX idx_compat_event_deliveries_pending ON compat_event_deliveries (next_attempt_at, id) WHERE (status = 'pending');

CREATE INDEX idx_compat_event_subscriptions_enabled_domain ON compat_event_subscriptions (domain) WHERE enabled;

CREATE INDEX idx_compat_group_config_auto_join ON compat_group_config (group_id) WHERE auto_join;

CREATE INDEX idx_compat_lc_bundle_artifacts_sha256 ON compat_lc_bundle_artifacts (sha256);

CREATE INDEX idx_compat_lc_bundles_name ON compat_lc_bundles (repository_key, name, created_millis DESC);

CREATE INDEX idx_compat_lc_evidence_bundle ON compat_lc_evidence (bundle_id, selector);

CREATE INDEX idx_compat_lc_evidence_subject ON compat_lc_evidence (subject_repository_key, subject_path);

CREATE INDEX idx_compat_lc_promoted_files_promotion ON compat_lc_promoted_files (promotion_id);

CREATE INDEX idx_compat_lc_promoted_files_repo_path ON compat_lc_promoted_files (repository_id, path);

CREATE INDEX idx_compat_lc_promotions_bundle ON compat_lc_promotions (bundle_id, created_millis DESC);

CREATE INDEX idx_compat_lc_promotions_env ON compat_lc_promotions (environment);

CREATE INDEX idx_compat_properties_key_value ON compat_properties (key, value);

CREATE INDEX idx_crash_reports_severity ON crash_reports (severity);

CREATE INDEX idx_crash_reports_signature ON crash_reports (error_signature);

CREATE INDEX idx_crash_reports_submitted ON crash_reports (submitted) WHERE (submitted = false);

CREATE INDEX idx_curation_pkg_attested ON curation_packages (staging_repo_id) WHERE (attestation_state = 'verified');

CREATE INDEX idx_curation_pkg_mcp_queue ON curation_packages (staging_repo_id, status, package_name) WHERE (format = 'mcp');

CREATE INDEX idx_curation_pkg_name ON curation_packages (staging_repo_id, package_name);

CREATE INDEX idx_curation_pkg_status ON curation_packages (staging_repo_id, status);

CREATE UNIQUE INDEX idx_curation_pkg_unique ON curation_packages (staging_repo_id, format, package_name, version, COALESCE(release, ''), COALESCE(architecture, ''));

CREATE INDEX idx_curation_rules_global ON curation_rules (priority) WHERE (staging_repo_id IS NULL);

CREATE INDEX idx_curation_rules_repo ON curation_rules (staging_repo_id) WHERE (staging_repo_id IS NOT NULL);

CREATE INDEX idx_curation_rules_scope_global ON curation_rules (priority) WHERE (scope = 'global');

CREATE UNIQUE INDEX idx_cve_history_artifact_cve ON cve_history (artifact_id, cve_id);

CREATE INDEX idx_cve_history_artifact_id ON cve_history (artifact_id);

CREATE INDEX idx_cve_history_cve_id ON cve_history (cve_id);

CREATE INDEX idx_cve_history_first_detected ON cve_history (first_detected_at DESC);

CREATE INDEX idx_cve_history_severity ON cve_history (severity);

CREATE INDEX idx_cve_history_status ON cve_history (status);

CREATE INDEX idx_device_sessions_decided_by_user_id ON device_sessions (decided_by_user_id);

CREATE INDEX idx_device_sessions_expires_at ON device_sessions (expires_at);

CREATE INDEX idx_dist_jobs_created ON distribution_jobs (created_at DESC);

CREATE INDEX idx_dist_targets_job ON distribution_job_targets (job_id);

CREATE INDEX idx_download_stats_artifact ON download_statistics (artifact_id, downloaded_at);

CREATE INDEX idx_download_stats_downloaded_at ON download_statistics (downloaded_at);

CREATE INDEX idx_download_stats_ip ON download_statistics (ip_address, downloaded_at);

CREATE INDEX idx_download_stats_user ON download_statistics (user_id, downloaded_at);

CREATE INDEX idx_download_tickets_expires ON download_tickets (expires_at);

CREATE INDEX idx_email_subscriptions_enabled ON email_subscriptions (enabled) WHERE (enabled = true);

CREATE INDEX idx_email_subscriptions_repo ON email_subscriptions (repository_id) WHERE (repository_id IS NOT NULL);

CREATE INDEX idx_env_advisory_transitions_environment ON environment_advisory_transitions (environment_id, detected_at);

CREATE INDEX idx_env_advisory_transitions_time ON environment_advisory_transitions (detected_at);

CREATE INDEX idx_environment_edges_environment ON environment_edges (environment_id, scope_environment, scope_platform);

CREATE INDEX idx_environment_packages_environment ON environment_packages (environment_id, scope_environment, scope_platform);

CREATE INDEX idx_environment_packages_identity ON environment_packages (ecosystem, name) WHERE (version IS NOT NULL);

CREATE INDEX idx_environment_packages_purl_base ON environment_packages (purl_base) WHERE (purl_base IS NOT NULL);

CREATE INDEX idx_finding_acknowledgements_digest ON finding_acknowledgements (checksum_sha256) WHERE (revoked_at IS NULL);

CREATE INDEX idx_finding_acknowledgements_lineage ON finding_acknowledgements (lineage_id) WHERE (revoked_at IS NULL);

CREATE INDEX idx_finding_acknowledgements_unrecorded_expiry ON finding_acknowledgements (expires_at) WHERE ((revoked_at IS NULL) AND (expires_at IS NOT NULL) AND (expiry_recorded_at IS NULL));

CREATE INDEX idx_format_handlers_enabled ON format_handlers (is_enabled) WHERE (is_enabled = true);

CREATE INDEX idx_format_handlers_format_key ON format_handlers (format_key);

CREATE INDEX idx_format_handlers_plugin_id ON format_handlers (plugin_id);

CREATE INDEX idx_generic_upload_staging_created_at ON generic_upload_staging (created_at);

CREATE INDEX idx_gov_activity_created ON governance_activity_log (created_at DESC);

CREATE INDEX idx_gov_eval_app ON governance_evaluations (application_id, evaluated_at DESC);

CREATE INDEX idx_gov_waivers_app ON governance_waivers (application_id, status);

CREATE INDEX idx_groups_external ON groups (external_source, external_provider_id, name);

CREATE INDEX idx_image_builds_repo_created ON image_builds (repository_id, created_at DESC);

CREATE INDEX idx_incus_upload_sessions_repo ON incus_upload_sessions (repository_id);

CREATE INDEX idx_incus_upload_sessions_updated ON incus_upload_sessions (updated_at);

CREATE INDEX idx_ldap_configs_enabled ON ldap_configs (is_enabled, priority);

CREATE INDEX idx_lfs_locks_repository_id ON lfs_locks (repository_id);

CREATE INDEX idx_license_policies_repo ON license_policies (repository_id);

CREATE UNIQUE INDEX idx_license_policies_repo_name ON license_policies (COALESCE(repository_id, '00000000-0000-0000-0000-000000000000'), name);

CREATE INDEX idx_lifecycle_policies_enabled ON lifecycle_policies (enabled) WHERE (enabled = true);

CREATE INDEX idx_lifecycle_policies_repo ON lifecycle_policies (repository_id);

CREATE INDEX idx_lifecycle_policy_repositories_repo ON lifecycle_policy_repositories (repository_id);

CREATE INDEX idx_manifest_blob_refs_blob ON manifest_blob_refs (blob_digest);

CREATE INDEX idx_maven_flat_object_owner_repository_id ON maven_flat_object_owner (repository_id);

CREATE INDEX idx_mcp_capability_snapshots_artifact ON mcp_capability_snapshots (artifact_id, source, created_at DESC);

CREATE INDEX idx_mcp_capability_snapshots_server ON mcp_capability_snapshots (repository_id, server_name, created_at DESC);

CREATE INDEX idx_mcp_ci_sessions_expires_at ON mcp_ci_sessions (expires_at);

CREATE INDEX idx_mcp_introspection_jobs_artifact ON mcp_introspection_jobs (artifact_id, created_at DESC);

CREATE INDEX idx_mcp_introspection_jobs_claimed_by_user ON mcp_introspection_jobs (claimed_by_user_id) WHERE (claimed_by_user_id IS NOT NULL);

CREATE INDEX idx_mcp_introspection_jobs_due ON mcp_introspection_jobs (kind, not_before) WHERE (status = 'pending');

CREATE INDEX idx_mcp_introspection_jobs_snapshot ON mcp_introspection_jobs (snapshot_id) WHERE (snapshot_id IS NOT NULL);

CREATE INDEX idx_mcp_namespace_proofs_namespace ON mcp_namespace_proofs (namespace);

CREATE INDEX idx_mcp_remote_seed_jobs_repository ON mcp_remote_seed_jobs (repository_id, created_at);

CREATE INDEX idx_mcp_resolve_jobs_due ON mcp_resolve_jobs (next_attempt_at);

CREATE UNIQUE INDEX idx_migration_items_job_source ON migration_items (job_id, source_path);

CREATE INDEX idx_migration_items_job_status ON migration_items (job_id, status);

CREATE INDEX idx_migration_items_job_type ON migration_items (job_id, item_type);

CREATE INDEX idx_migration_jobs_created_by ON migration_jobs (created_by);

CREATE INDEX idx_migration_jobs_status ON migration_jobs (status);

CREATE INDEX idx_nexus_capabilities_type ON nexus_capabilities (type);

CREATE UNIQUE INDEX idx_nexus_realm_tokens_realm_key ON nexus_realm_tokens (realm, key);

CREATE INDEX idx_nexus_repair_plan_details_plan ON nexus_repair_plan_details (plan_id, id);

CREATE INDEX idx_nexus_sessions_last_seen ON nexus_sessions (last_seen);

CREATE INDEX idx_nexus_sessions_user_id ON nexus_sessions (user_id);

CREATE INDEX idx_nexus_tasks_due ON nexus_tasks (next_run) WHERE (enabled AND (next_run IS NOT NULL));

CREATE INDEX idx_nexus_tasks_type ON nexus_tasks (type);

CREATE INDEX idx_oci_blobs_digest ON oci_blobs (digest);

CREATE INDEX idx_oci_blobs_repo_digest ON oci_blobs (repository_id, digest);

CREATE INDEX idx_oci_blobs_storage_key ON oci_blobs (storage_key);

CREATE UNIQUE INDEX idx_oci_gc_candidates_object ON oci_gc_candidates (storage_backend, storage_path, storage_key);

CREATE INDEX idx_oci_gc_candidates_recorded_at ON oci_gc_candidates (recorded_at);

CREATE INDEX idx_oci_image_blobs_digest ON oci_image_blobs (repository_id, digest);

CREATE INDEX idx_oci_image_manifests_digest ON oci_image_manifests (repository_id, digest);

CREATE INDEX idx_oci_manifest_refs_child ON oci_manifest_refs (child_digest);

CREATE INDEX idx_oci_manifest_subjects_subject ON oci_manifest_subjects (repository_id, subject_digest);

CREATE INDEX idx_oci_manifests_subject ON oci_manifests (repository_id, subject_digest) WHERE (subject_digest IS NOT NULL);

CREATE INDEX idx_oci_tags_digest ON oci_tags (manifest_digest);

CREATE INDEX idx_oci_tags_repo_name ON oci_tags (repository_id, name);

CREATE INDEX idx_oci_upload_cleanup_keys_created ON oci_upload_cleanup_keys (created_at);

CREATE INDEX idx_oci_upload_cleanup_keys_pending_delete ON oci_upload_cleanup_keys (pending_delete_at) WHERE (pending_delete_at IS NOT NULL);

CREATE INDEX idx_oci_upload_cleanup_keys_repo ON oci_upload_cleanup_keys (repository_id);

CREATE INDEX idx_oci_upload_cleanup_keys_storage_key ON oci_upload_cleanup_keys (storage_key);

CREATE INDEX idx_oci_upload_cleanup_keys_storage_write_completed ON oci_upload_cleanup_keys (storage_write_completed_at);

CREATE INDEX idx_oci_upload_parts_session ON oci_upload_parts (upload_session_id, part_index);

CREATE INDEX idx_oci_upload_parts_storage_key ON oci_upload_parts (storage_key);

CREATE INDEX idx_oci_upload_sessions_repo ON oci_upload_sessions (repository_id);

CREATE INDEX idx_oci_upload_sessions_storage_temp_key ON oci_upload_sessions (storage_temp_key);

CREATE INDEX idx_oci_upload_sessions_updated_at ON oci_upload_sessions (updated_at);

CREATE INDEX idx_oidc_configs_enabled ON oidc_configs (is_enabled);

CREATE INDEX idx_package_versions_package_id ON package_versions (package_id);

CREATE INDEX idx_packages_name ON packages (name);

CREATE INDEX idx_packages_repository_id ON packages (repository_id);

CREATE INDEX idx_password_expiry_notifications_user ON password_expiry_notifications (user_id);

CREATE INDEX idx_password_history_user_id ON password_history (user_id, created_at DESC);

CREATE INDEX idx_peer_cache_entries_lru ON peer_cache_entries (peer_instance_id, last_accessed_at);

CREATE INDEX idx_peer_cache_entries_peer ON peer_cache_entries (peer_instance_id);

CREATE INDEX idx_peer_connections_quality ON peer_connections (source_peer_id, latency_ms, bandwidth_estimate_bps DESC) WHERE (status = 'active');

CREATE INDEX idx_peer_connections_source_peer ON peer_connections (source_peer_id, status) WHERE (status = 'active');

CREATE INDEX idx_peer_connections_target_peer ON peer_connections (target_peer_id, status) WHERE (status = 'active');

CREATE UNIQUE INDEX idx_peer_instance_identity_singleton ON peer_instance_identity ((1));

CREATE INDEX idx_peer_instance_labels_key_value ON peer_instance_labels (label_key, label_value);

CREATE INDEX idx_peer_instance_labels_peer ON peer_instance_labels (peer_instance_id);

CREATE INDEX idx_peer_instances_region ON peer_instances (region);

CREATE INDEX idx_peer_instances_status ON peer_instances (status);

CREATE INDEX idx_peer_repo_subscriptions_peer ON peer_repo_subscriptions (peer_instance_id);

CREATE INDEX idx_peer_repo_subscriptions_policy ON peer_repo_subscriptions (policy_id) WHERE (policy_id IS NOT NULL);

CREATE INDEX idx_peer_repo_subscriptions_repo ON peer_repo_subscriptions (repository_id);

CREATE INDEX idx_peer_repo_subscriptions_schedule ON peer_repo_subscriptions (peer_instance_id, last_replicated_at) WHERE (replication_schedule IS NOT NULL);

CREATE INDEX idx_permissions_principal ON permissions (principal_type, principal_id);

CREATE INDEX idx_permissions_target ON permissions (target_type, target_id);

CREATE INDEX idx_plugin_config_plugin ON plugin_config (plugin_id);

CREATE INDEX idx_plugin_events_plugin ON plugin_events (plugin_id, created_at);

CREATE INDEX idx_plugin_events_severity ON plugin_events (severity, created_at);

CREATE INDEX idx_plugin_hooks_type ON plugin_hooks (hook_type, is_enabled, priority);

CREATE INDEX idx_plugins_status ON plugins (status);

CREATE INDEX idx_plugins_type ON plugins (plugin_type);

CREATE INDEX idx_promotion_approvals_requested ON promotion_approvals (requested_at DESC);

CREATE INDEX idx_promotion_approvals_source ON promotion_approvals (source_repo_id);

CREATE INDEX idx_promotion_approvals_status ON promotion_approvals (status);

CREATE INDEX idx_promotion_history_artifact ON promotion_history (artifact_id);

CREATE INDEX idx_promotion_history_created ON promotion_history (created_at);

CREATE INDEX idx_promotion_history_source ON promotion_history (source_repo_id);

CREATE INDEX idx_promotion_history_status ON promotion_history (status);

CREATE INDEX idx_promotion_history_target ON promotion_history (target_repo_id);

CREATE INDEX idx_promotion_rules_enabled ON promotion_rules (is_enabled) WHERE (is_enabled = true);

CREATE INDEX idx_promotion_rules_source ON promotion_rules (source_repo_id);

CREATE INDEX idx_proxy_cache_download_holds ON proxy_cache_artifacts (quarantine_until, cached_at DESC) WHERE ((quarantine_released_at IS NULL) AND (quarantine_until IS NOT NULL));

CREATE INDEX idx_proxy_cache_repo ON proxy_cache_artifacts (repository_id);

CREATE INDEX idx_proxy_cache_repo_checksum ON proxy_cache_artifacts (repository_id, checksum_sha256);

CREATE INDEX idx_proxy_cache_seed_jobs_repository ON proxy_cache_seed_jobs (repository_id, created_at);

CREATE INDEX idx_proxy_cache_storage_key ON proxy_cache_artifacts (storage_key);

CREATE INDEX idx_proxy_dl_stats_cache ON proxy_download_statistics (proxy_cache_id, downloaded_at);

CREATE INDEX idx_proxy_dl_stats_checksum ON proxy_download_statistics (checksum_sha256, downloaded_at) WHERE (checksum_sha256 IS NOT NULL);

CREATE INDEX idx_proxy_dl_stats_downloaded_at ON proxy_download_statistics (downloaded_at);

CREATE INDEX idx_proxy_dl_stats_ip ON proxy_download_statistics (ip_address, downloaded_at);

CREATE INDEX idx_proxy_dl_stats_repo_path ON proxy_download_statistics (repository_id, path, downloaded_at);

CREATE INDEX idx_proxy_dl_stats_user ON proxy_download_statistics (user_id, downloaded_at);

CREATE INDEX idx_proxy_scan_checksum ON proxy_scan_results (checksum_sha256, scan_type);

CREATE INDEX idx_proxy_scan_findings_cve ON proxy_scan_findings (cve_id);

CREATE INDEX idx_proxy_scan_findings_digest ON proxy_scan_findings (checksum_sha256, scan_type);

CREATE INDEX idx_proxy_scan_packages_digest ON proxy_scan_packages (checksum_sha256, scan_type);

CREATE INDEX idx_pypi_project_tracks_repo_name ON pypi_project_tracks (repository_id, normalized_name);

CREATE INDEX idx_qci_artifact ON quality_check_issues (artifact_id);

CREATE INDEX idx_qci_check_result ON quality_check_issues (check_result_id);

CREATE INDEX idx_qci_severity ON quality_check_issues (severity);

CREATE INDEX idx_qcr_artifact ON quality_check_results (artifact_id);

CREATE INDEX idx_qcr_artifact_type ON quality_check_results (artifact_id, check_type, status) WHERE ((status) = 'completed');

CREATE INDEX idx_qcr_check_type ON quality_check_results (check_type);

CREATE INDEX idx_qcr_created ON quality_check_results (created_at DESC);

CREATE INDEX idx_qcr_repo_status ON quality_check_results (repository_id, status);

CREATE INDEX idx_qge_artifact ON quality_gate_evaluations (artifact_id);

CREATE INDEX idx_qge_evaluated ON quality_gate_evaluations (evaluated_at DESC);

CREATE INDEX idx_qge_gate ON quality_gate_evaluations (quality_gate_id);

CREATE INDEX idx_quality_gates_enabled ON quality_gates (is_enabled) WHERE (is_enabled = true);

CREATE INDEX idx_quality_gates_repo ON quality_gates (repository_id);

CREATE INDEX idx_repo_path_stats_repo_depth ON repository_path_storage_stats (repository_id, depth);

CREATE INDEX idx_repositories_project_id ON repositories (project_id);

CREATE INDEX idx_repositories_replication_priority ON repositories (replication_priority) WHERE (replication_priority <> 'local_only');

CREATE INDEX idx_repositories_visibility ON repositories (visibility) WHERE (visibility <> 'private');

CREATE INDEX idx_repository_config_key ON repository_config (repository_id, key);

CREATE INDEX idx_repository_config_repo ON repository_config (repository_id);

CREATE UNIQUE INDEX idx_repository_delete_jobs_active ON repository_delete_jobs (repository_id) WHERE (status IN ('pending', 'running'));

CREATE INDEX idx_repository_labels_key_value ON repository_labels (label_key, label_value);

CREATE INDEX idx_repository_labels_repo ON repository_labels (repository_id);

CREATE INDEX idx_repository_metrics_date ON repository_metrics (snapshot_date DESC);

CREATE INDEX idx_repository_metrics_repo ON repository_metrics (repository_id, snapshot_date DESC);

CREATE INDEX idx_repository_version_packages_filename ON repository_version_packages (version_id, frozen_filename);

CREATE INDEX idx_repository_versions_repo ON repository_versions (repository_id, version_number);

CREATE INDEX idx_restore_jobs_status ON restore_jobs (status, created_at);

CREATE INDEX idx_rhs_health_grade ON repo_health_scores (health_grade);

CREATE INDEX idx_role_assignments_repository_id ON role_assignments (repository_id);

CREATE INDEX idx_runtime_snapshots_cluster ON runtime_snapshots (cluster_id, captured_at DESC);

CREATE INDEX idx_runtime_workloads_cluster ON runtime_workloads (cluster_id, namespace);

CREATE INDEX idx_runtime_workloads_digest ON runtime_workloads (image_digest);

CREATE INDEX idx_saml_configs_enabled ON saml_configs (is_enabled);

CREATE UNIQUE INDEX idx_sbom_artifact_format ON sbom_documents (artifact_id, format);

CREATE INDEX idx_sbom_artifact_id ON sbom_documents (artifact_id);

CREATE INDEX idx_sbom_components_name ON sbom_components (name);

CREATE INDEX idx_sbom_components_purl ON sbom_components (purl);

CREATE INDEX idx_sbom_components_sbom_id ON sbom_components (sbom_id);

CREATE INDEX idx_sbom_content_hash ON sbom_documents (content_hash);

CREATE INDEX idx_sbom_format ON sbom_documents (format);

CREATE INDEX idx_sbom_generated_at ON sbom_documents (generated_at DESC);

CREATE INDEX idx_sbom_repository_id ON sbom_documents (repository_id);

CREATE INDEX idx_scan_configs_repo ON scan_configs (repository_id);

CREATE INDEX idx_scan_findings_acknowledged ON scan_findings (is_acknowledged) WHERE (is_acknowledged = false);

CREATE INDEX idx_scan_findings_artifact ON scan_findings (artifact_id);

CREATE INDEX idx_scan_findings_cve ON scan_findings (cve_id) WHERE (cve_id IS NOT NULL);

CREATE INDEX idx_scan_findings_scan ON scan_findings (scan_result_id);

CREATE INDEX idx_scan_findings_severity ON scan_findings (severity);

CREATE INDEX idx_scan_policies_enabled ON scan_policies (is_enabled) WHERE (is_enabled = true);

CREATE INDEX idx_scan_policies_repo ON scan_policies (repository_id);

CREATE INDEX idx_scan_queue_artifact_id ON scan_queue (artifact_id) WHERE (artifact_id IS NOT NULL);

CREATE INDEX idx_scan_queue_claim_expiry ON scan_queue (claim_expires_at) WHERE (state = 'running');

CREATE INDEX idx_scan_queue_pending_claim ON scan_queue (priority DESC, created_at) WHERE (state = 'pending');

CREATE INDEX idx_scan_queue_repository_id ON scan_queue (repository_id) WHERE (repository_id IS NOT NULL);

CREATE INDEX idx_scan_rescan_ledger_enqueued_at ON scan_rescan_ledger (enqueued_at);

CREATE INDEX idx_scan_results_artifact ON scan_results (artifact_id);

-- Ordered indexes used by the projection. DESC already places nulls last.
CREATE INDEX idx_scan_results_latest_per_artifact_type ON scan_results
    (artifact_id, scan_type, completed_at DESC, created_at DESC) WHERE status = 'completed';
CREATE INDEX idx_scan_results_running_started ON scan_results (started_at, id) WHERE status = 'running';
CREATE INDEX idx_artifacts_download_holds_quarantine ON artifacts
    (quarantine_status, quarantine_until, created_at DESC)
    WHERE is_deleted = false AND quarantine_status IN ('quarantined', 'rejected');
CREATE INDEX idx_artifacts_repo_cocoapods_shard ON artifacts
    (repository_id, substr(md5(name), 1, 3)) WHERE is_deleted = false;
CREATE INDEX idx_artifacts_repo_path_pattern ON artifacts
    (repository_id, path COLLATE NOCASE) WHERE is_deleted = false;
CREATE INDEX idx_artifacts_repo_reverse_path ON artifacts
    (repository_id, reverse(path) COLLATE NOCASE) WHERE is_deleted = false;
CREATE INDEX idx_edge_nodes_schedulable ON peer_instances
    (status, active_transfers, concurrent_transfers_limit) WHERE status IN ('online', 'syncing');
CREATE INDEX idx_mcp_version_tombstones_name_ci ON mcp_version_tombstones (repository_id, lower(name));
CREATE INDEX idx_password_expiry_notifications_retry ON password_expiry_notifications
    (claim_expires_at) WHERE status IN ('claimed', 'failed');
CREATE INDEX idx_proxy_cache_seed_jobs_claimable ON proxy_cache_seed_jobs
    (status, claim_expires_at) WHERE status IN ('pending', 'running');
CREATE INDEX idx_repository_delete_jobs_claimable ON repository_delete_jobs
    (status, claim_expires_at) WHERE status IN ('pending', 'running');

CREATE INDEX idx_scan_results_created ON scan_results (created_at DESC);

CREATE INDEX idx_scan_results_dedup_local ON scan_results (checksum_sha256, scan_type, pin_identity) WHERE (((status) = 'completed') AND (origin = 'local_scan'));

CREATE INDEX idx_scan_results_inventory_status ON scan_results (inventory_status) WHERE (inventory_status <> 'complete');

CREATE INDEX idx_scan_results_repo_status ON scan_results (repository_id, status);

CREATE INDEX idx_service_health_log_service ON service_health_log (service_name, checked_at DESC);

CREATE INDEX idx_service_health_log_time ON service_health_log (checked_at DESC);

CREATE INDEX idx_signing_key_attestations_fingerprint ON signing_key_trust_attestations (issuer_fingerprint);

CREATE INDEX idx_signing_key_audit_key ON signing_key_audit (signing_key_id);

CREATE INDEX idx_signing_key_audit_time ON signing_key_audit (created_at);

CREATE INDEX idx_signing_keys_fingerprint ON signing_keys (fingerprint) WHERE (fingerprint IS NOT NULL);

CREATE UNIQUE INDEX idx_signing_keys_hex_registry_per_repo ON signing_keys (repository_id) WHERE (((name) = 'hex-registry') AND (repository_id IS NOT NULL) AND (is_active = true));

CREATE INDEX idx_signing_keys_repo ON signing_keys (repository_id) WHERE (is_active = true);

CREATE INDEX idx_source_connections_created_by ON source_connections (created_by);

CREATE INDEX idx_sso_exchange_codes_expires ON sso_exchange_codes (expires_at);

CREATE INDEX idx_sso_sessions_state ON sso_sessions (state);

CREATE INDEX idx_storage_metrics_date ON storage_metrics (snapshot_date DESC);

CREATE INDEX idx_storage_scrub_findings_repository ON storage_scrub_findings (repository_id);

CREATE INDEX idx_storage_scrub_findings_status ON storage_scrub_findings (status, updated_at DESC);

CREATE INDEX idx_sync_policies_enabled ON sync_policies (enabled) WHERE (enabled = true);

CREATE INDEX idx_sync_policies_precedence ON sync_policies (precedence, created_at);

CREATE INDEX idx_sync_tasks_artifact_id ON sync_tasks (artifact_id);

CREATE INDEX idx_sync_tasks_claim_expiry ON sync_tasks (claim_expires_at) WHERE (status = 'in_progress');

CREATE INDEX idx_sync_tasks_peer_status ON sync_tasks (peer_instance_id, status);

CREATE INDEX idx_sync_tasks_pending_claim ON sync_tasks (peer_instance_id, priority DESC, created_at) WHERE (status = 'pending');

CREATE INDEX idx_sync_tasks_priority ON sync_tasks (status, priority DESC, created_at);

CREATE INDEX idx_sync_tasks_retriable ON sync_tasks (peer_instance_id, status) WHERE (status = 'failed');

CREATE INDEX idx_transfer_chunks_pending ON transfer_chunks (session_id, chunk_index) WHERE (status = 'pending');

CREATE INDEX idx_transfer_chunks_session_status ON transfer_chunks (session_id, status);

CREATE INDEX idx_transfer_sessions_artifact ON transfer_sessions (artifact_id);

CREATE INDEX idx_transfer_sessions_requesting_peer ON transfer_sessions (requesting_peer_id, status);

CREATE INDEX idx_upload_chunks_session ON upload_chunks (session_id);

CREATE INDEX idx_upload_sessions_expires ON upload_sessions (expires_at);

CREATE INDEX idx_upload_sessions_replication_path ON upload_sessions (repository_id, artifact_path) WHERE (is_replication = true);

CREATE INDEX idx_upload_sessions_status ON upload_sessions (status);

CREATE INDEX idx_upload_sessions_unpurged_staging ON upload_sessions (updated_at) WHERE (staged_in_storage AND (staging_purged_at IS NULL));

CREATE INDEX idx_upload_sessions_user ON upload_sessions (user_id);

CREATE INDEX idx_user_group_members_group_id ON user_group_members (group_id);

CREATE INDEX idx_users_external_id ON users (auth_provider, external_id);

CREATE INDEX idx_users_ldap_provider_id ON users (ldap_provider_id) WHERE (ldap_provider_id IS NOT NULL);

CREATE INDEX idx_users_service_account ON users (is_service_account) WHERE (is_service_account = true);

CREATE INDEX idx_users_username ON users (username);

CREATE INDEX idx_users_username_lower ON users (lower((username)));

CREATE INDEX idx_webhook_deliveries_retry ON webhook_deliveries (next_retry_at) WHERE ((success = false) AND (attempts < max_attempts) AND (next_retry_at IS NOT NULL));

CREATE INDEX idx_webhook_deliveries_success ON webhook_deliveries (webhook_id, success, created_at);

CREATE INDEX idx_webhook_deliveries_webhook ON webhook_deliveries (webhook_id, created_at);

CREATE INDEX idx_webhooks_enabled ON webhooks (is_enabled);

CREATE INDEX idx_webhooks_repo ON webhooks (repository_id);

CREATE INDEX idx_webhooks_secret_previous_expires_at ON webhooks (secret_previous_expires_at) WHERE (secret_previous_encrypted IS NOT NULL);

CREATE INDEX ix_compat_xr_artifacts_repo ON compat_xr_artifacts (repository_id);

CREATE INDEX ix_compat_xr_audit_log_occurred ON compat_xr_audit_log (occurred_at DESC);

CREATE INDEX ix_compat_xr_component_issues_issue ON compat_xr_component_issues (issue_id);

CREATE INDEX ix_compat_xr_components_component ON compat_xr_components (component_id);

CREATE INDEX ix_compat_xr_findings_issue ON compat_xr_findings (issue_id);

CREATE INDEX ix_compat_xr_graph_scans_created ON compat_xr_graph_scans (created_at);

CREATE INDEX ix_compat_xr_ignore_rules_live ON compat_xr_ignore_rules (created_at) WHERE (deleted_at IS NULL);

CREATE INDEX ix_compat_xr_issues_custom ON compat_xr_issues (issue_id) WHERE (provider = 'Custom');

CREATE INDEX ix_compat_xr_issues_osv_pending ON compat_xr_issues (created_at) WHERE (osv_at IS NULL);

CREATE INDEX ix_compat_xr_policies_project ON compat_xr_policies (project_key) WHERE (project_key IS NOT NULL);

CREATE INDEX ix_compat_xr_reports_kind ON compat_xr_reports (kind);

CREATE INDEX ix_compat_xr_violations_artifact ON compat_xr_violations (artifact_id);

CREATE INDEX ix_compat_xr_violations_blocking ON compat_xr_violations (artifact_id) WHERE (is_blocking AND (ignore_rule_id IS NULL));

CREATE INDEX ix_compat_xr_watch_policies_policy ON compat_xr_watch_policies (policy_id);

CREATE INDEX nexus_cleanup_runs_created_at_idx ON nexus_cleanup_runs (created_at);

CREATE INDEX oci_blobs_pending_delete_idx ON oci_blobs (pending_delete_at) WHERE (pending_delete_at IS NOT NULL);

CREATE INDEX package_install_scripts_artifact_id_idx ON package_install_scripts (artifact_id);

CREATE UNIQUE INDEX package_install_scripts_unique_idx ON package_install_scripts (artifact_id, path);

CREATE INDEX package_vendored_components_artifact_id_idx ON package_vendored_components (artifact_id);

CREATE UNIQUE INDEX package_vendored_components_unique_idx ON package_vendored_components (artifact_id, name, COALESCE(version, ''));

CREATE INDEX refresh_token_jti_expires_at_idx ON refresh_token_jti (expires_at);

CREATE INDEX refresh_token_jti_user_family_idx ON refresh_token_jti (user_id, family_id);

CREATE INDEX rpm_repodata_dirty_root_idx ON rpm_repodata_dirty (repository_id, root);

CREATE INDEX rpm_repodata_roots_pending_idx ON rpm_repodata_roots (dirty_since) WHERE ((dirty_since IS NOT NULL) OR (retry_at IS NOT NULL));

CREATE INDEX scan_packages_artifact_id_idx ON scan_packages (artifact_id);

CREATE INDEX scan_packages_scan_result_id_idx ON scan_packages (scan_result_id);

CREATE UNIQUE INDEX scan_packages_unique_per_scan ON scan_packages (scan_result_id, name, COALESCE(version, ''));

CREATE INDEX session_family_revocations_expires_at_idx ON session_family_revocations (expires_at);

CREATE INDEX totp_pending_jti_expires_at_idx ON totp_pending_jti (expires_at);

CREATE UNIQUE INDEX uq_compat_af_replications_key ON compat_af_replications (replication_key);

CREATE UNIQUE INDEX uq_compat_af_replications_pull ON compat_af_replications (repository_id) WHERE (url IS NULL);

CREATE UNIQUE INDEX uq_compat_af_replications_target ON compat_af_replications (repository_id, url) WHERE (url IS NOT NULL);

CREATE UNIQUE INDEX uq_compat_ax_environments_global ON compat_ax_environments (name) WHERE (project_id IS NULL);

CREATE UNIQUE INDEX uq_compat_ax_environments_project ON compat_ax_environments (project_id, name) WHERE (project_id IS NOT NULL);

CREATE UNIQUE INDEX uq_compat_ax_project_members_group ON compat_ax_project_members (project_id, group_id) WHERE (group_id IS NOT NULL);

CREATE UNIQUE INDEX uq_compat_ax_project_members_user ON compat_ax_project_members (project_id, user_id) WHERE (user_id IS NOT NULL);

CREATE UNIQUE INDEX uq_compat_ax_repo_shares_all ON compat_ax_repo_shares (repository_id) WHERE (target_project_id IS NULL);

CREATE UNIQUE INDEX uq_compat_ax_repo_shares_project ON compat_ax_repo_shares (repository_id, target_project_id) WHERE (target_project_id IS NOT NULL);

CREATE UNIQUE INDEX uq_compat_ax_roles_global ON compat_ax_roles (name) WHERE (project_id IS NULL);

CREATE UNIQUE INDEX uq_compat_ax_roles_project ON compat_ax_roles (project_id, name) WHERE (project_id IS NOT NULL);

CREATE UNIQUE INDEX uq_compat_lc_bundles_live ON compat_lc_bundles (repository_key, name, version) WHERE (deleted_at IS NULL);

CREATE UNIQUE INDEX uq_compat_lc_stages_scope_name ON compat_lc_stages (COALESCE(project_key, ''), lower(name));

CREATE UNIQUE INDEX uq_finding_acknowledgements_live ON finding_acknowledgements (COALESCE(repository_id, '00000000-0000-0000-0000-000000000000'), checksum_sha256, finding_class, advisory_key, component_key, component_version_key) WHERE (revoked_at IS NULL);

CREATE UNIQUE INDEX uq_mcp_capability_snapshots_declared ON mcp_capability_snapshots (artifact_id, COALESCE(origin, ''), content_hash) WHERE (source = 'publisher_declared');

CREATE UNIQUE INDEX uq_mcp_introspection_jobs_open ON mcp_introspection_jobs (artifact_id, kind, target_key) WHERE (status IN ('pending', 'claimed'));

CREATE UNIQUE INDEX uq_oci_upload_cleanup_keys_repo_key ON oci_upload_cleanup_keys (repository_id, storage_key);

CREATE UNIQUE INDEX uq_proxy_scan_findings ON proxy_scan_findings (checksum_sha256, scan_type, cve_id, COALESCE(package_name, ''), COALESCE(package_version, ''));

CREATE UNIQUE INDEX uq_proxy_scan_packages ON proxy_scan_packages (checksum_sha256, scan_type, name, COALESCE(version, ''));

CREATE UNIQUE INDEX uq_scan_queue_artifact_active ON scan_queue (kind, artifact_id) WHERE ((state IN ('pending', 'running')) AND (artifact_id IS NOT NULL));

CREATE UNIQUE INDEX uq_scan_queue_digest_active ON scan_queue (kind, digest) WHERE ((state IN ('pending', 'running')) AND (digest IS NOT NULL) AND (kind <> 'hosted_image'));

CREATE UNIQUE INDEX uq_scan_queue_hosted_image_active ON scan_queue (repository_id, digest) WHERE ((kind = 'hosted_image') AND (state IN ('pending', 'running')));

CREATE UNIQUE INDEX ux_compat_xr_licenses_custom_lower ON compat_xr_licenses_custom (lower(name));

CREATE UNIQUE INDEX webhook_signing_keys_one_active ON webhook_signing_keys ((true)) WHERE (retired_at IS NULL);

CREATE VIEW scan_findings_effective AS  SELECT sf.id,
    sf.scan_result_id,
    sf.artifact_id,
    sf.severity,
    sf.title,
    sf.description,
    sf.cve_id,
    sf.affected_component,
    sf.affected_version,
    sf.fixed_version,
    sf.source,
    sf.source_url,
    sf.created_at,
    sf.finding_class,
    (ack.id IS NOT NULL) AS is_acknowledged,
    ack.id AS acknowledgement_id,
    ack.acknowledged_by,
    ack.reason AS acknowledged_reason,
    ack.acknowledged_at,
    ack.expires_at AS acknowledgement_expires_at
   FROM (scan_findings sf
     LEFT JOIN ( SELECT * FROM (SELECT ROW_NUMBER() OVER (PARTITION BY a.id,fa.finding_class,fa.advisory_key,fa.component_key,fa.component_version_key ORDER BY (fa.repository_id IS NULL),fa.acknowledged_at DESC) AS position, a.id AS artifact_id,
            fa.id,
            fa.finding_class,
            fa.advisory_key,
            fa.component_key,
            fa.component_version_key,
            fa.max_severity_rank,
            fa.acknowledged_by,
            fa.reason,
            fa.acknowledged_at,
            fa.expires_at
           FROM (finding_acknowledgements fa
             JOIN artifacts a ON (((a.checksum_sha256 = fa.checksum_sha256) AND ((fa.repository_id = a.repository_id) OR (fa.repository_id IS NULL)))))
          WHERE ((fa.revoked_at IS NULL) AND ((fa.expires_at IS NULL) OR (fa.expires_at > clock_time())))
          ) WHERE position = 1) ack ON (((ack.artifact_id = sf.artifact_id) AND (ack.finding_class = sf.finding_class) AND (ack.advisory_key = finding_advisory_key((sf.cve_id), sf.title)) AND (ack.component_key = finding_component_key(sf.affected_component)) AND (ack.component_version_key = finding_component_key(sf.affected_version)) AND (finding_severity_rank((sf.severity)) <= ack.max_severity_rank))));

CREATE TABLE migration_sync_history(
 source_connection_id TEXT NOT NULL REFERENCES source_connections(id) ON DELETE CASCADE,
 repository_key TEXT NOT NULL,
 synced_at TEXT NOT NULL,
 PRIMARY KEY(source_connection_id,repository_key)
);
