---
section: Security
issues: [#0000]
---
- **wasmtime and wasmtime-wasi are bumped to 36.0.25 and cookie to 0.18.4** (#0000). This clears the wasmtime advisories of December 2026 (RUSTSEC-2026-0633, -0634, -0637 to -0640, -0642, -0646, -0648, -0691 and -0693) and RUSTSEC-2026-0594 for cookie. curve25519-dalek RUSTSEC-2026-0620 is recorded as not applicable: the advisory is in the AVX-512 backend, which 4.1.3 builds only on a nightly compiler.
