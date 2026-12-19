---
section: Fixed
issues: [#0000]
---
- **`/metrics` describes every series, exports unlabelled counters from startup, and `ak_storage_used_bytes` no longer jumps between two values** (#0000). No metric carried a `# HELP` text, and a counter only appeared after its first event, so Grafana showed "No data" and `rate()` missed the first increment. Every metric now has a description, and counters without labels are exported at 0 from startup; a unit test fails when a metric is recorded without a catalogue entry. With a storage quota set, the scheduler and the quota meter both wrote `ak_storage_used_bytes` with different figures (live artifact size against the usage ledger); the ledger now owns it, and the live artifact size is the new `ak_artifact_bytes`.
