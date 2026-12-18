---
title: Packages, artifacts and versions
description: The difference between a stored file, a package and a package version, and how Arsenal derives one from the other.
order: 4
---

# Packages, artifacts and versions

Arsenal shows the same content in two ways: as files in repositories, and as packages with versions.

## Artifacts

An **artifact** is one stored file at a path in a repository, for example `libs-release-local/com/acme/app/1.4.0/app-1.4.0.jar`. Each artifact has:

- a **path** and a **name**;
- a **size**, a creation and modification time, and who created and changed it;
- **checksums**: SHA-1, MD5 and SHA-256 on the compatibility backend, SHA-256 on the native backend;
- **properties**: key/value pairs you or the server set (see [Properties](/docs/artifacts/properties));
- download statistics on the compatibility backend.

Folders are part of the path. They carry properties too, but they are not artifacts. You work with artifacts in [Artifacts](/artifacts); see [Browsing repositories](/docs/artifacts/browsing).

## Packages

A **package** is a named unit of a package format, such as the npm package `left-pad` or the Maven artifact `com.acme:app`. One package can have files in several repositories.

The [Packages](/packages) page builds packages from the stored files. For each file it reads the name and version from the format's own properties when the server recorded them, otherwise from the file's path:

| Format | Where the name and version come from |
|---|---|
| Maven, Gradle | The folders: `group/path/artifact/version/`, shown as `group:artifact`. |
| npm | The package folder and the `.tgz` file name. |
| PyPI | The file name or the recorded PyPI metadata. |
| Docker / OCI | The image folder and tag; each tag is a version. |
| Debian, CRAN | The `name_version` part of the file name. |
| Helm | The chart file name `name-version.tgz`. |

Checksum files, `maven-metadata.xml`, indexes and loose files do not belong to a package. Virtual repositories are skipped so nothing is counted twice.

## Versions

A **version** is the set of files of one package with one version number. Its page shows a summary, the readme if it has one, the files, the repositories that hold them and the build runs that published them.

Some versions carry a badge:

| Badge | Meaning |
|---|---|
| **Latest** | The newest version of the package. |
| **Integration** | A Maven snapshot version. |
| **Skill** | The version contains a `SKILL.md`; its metadata block is shown on the version page. |

## On the native backend

The native backend has no package view. You work with individual files, identified by repository, path and SHA-256. Models are the exception: the model hub groups model files into model versions; see [Models](/docs/models/index).
