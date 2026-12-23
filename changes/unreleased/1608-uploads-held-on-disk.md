---
section: Fixed
issues: [#1608]
---
- **Uploads through the Nexus and Artifactory APIs no longer sit in memory as a whole** (#1608). The publish handlers of alpine, ansible, apt, cargo, composer, conan, conda, Git LFS, go, helm, npm, nuget, pub, pypi, r, rubygems, swift, terraform and yum need the whole package to read its name and version, and read it onto the heap for that, as did HuggingFace commits, remote Debian packages and the `ETag` of a Docker blob. They now keep at most a few MiB in memory and the rest in a temporary file that disappears by itself. The temporary directory (`TMPDIR`) needs room for the uploads that are in flight. An npm publish document is still parsed in memory, since the tarball is part of its JSON.
