---
section: Added
issues: [#0000]
---
- **SBOM export and SBOM search in the Xray API** (#0000). `POST /xray/api/v2/component/exportDetails` returns a zip with CycloneDX 1.7 JSON or XML (optionally with VEX `vulnerabilities[]`), SPDX 2.3 JSON or XLSX, SPDX 3.0.1 JSON-LD (vulnerabilities and CVSS assessment relationships, no VEX status relationships), and the security, licence, violation and op-risk exports as JSON, CSV or PDF plus `Scan_Status.csv`. It refuses requests with the original's texts. ML models export as `machine-learning-model` with a `pkg:model/` purl. `GET /api/v1/scan/sbom/<id>` downloads a graph scan's SBOM. The SBOM store search (`search/impactedResources`, `pkgs`, `pkgVersions`, `counters/pkgs`, `componentsByVulnerability`, `vulnerabilitiesByAgg`, `saasbom`) reads what was scanned in indexed repositories, and `jf sbom-enrich` adds the known vulnerabilities to a given SBOM.
