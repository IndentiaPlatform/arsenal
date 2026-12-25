---
section: Security
issues: [#11]
---
- **Bump source-built curl and libcurl to 8.24.0** (#11). `docker/Dockerfile.backend` and `docker/Dockerfile.openscap` now pin curl 8.24.0, with the tarball SHA-256 verified against Daniel Stenberg's release key. This clears all advisories reported against the previous 8.23.0 pin.
