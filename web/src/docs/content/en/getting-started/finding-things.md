---
title: Finding things
description: Use the header search, the search palette and the search page to find artifacts, packages, builds and release bundles.
order: 3
---

# Finding things

The header search is the quickest way to find something. How it works depends on the backend.

## Header search on the compatibility backend

The header holds a type picker and a search field.

1. In the type picker (**Search in**), choose **Artifacts**, **Packages**, **Builds** or **Release bundles**.
2. Type a name in the search field. Use `*` and `?` as wildcards.
3. Press **Enter**. The [Search](/search) page opens with the results.

For artifacts you can also search a path pattern inside one repository: `libs-release-local:com/**/*.jar`. A plain word without wildcards matches any name that contains it.

## The search palette

Press **Ctrl K** (**⌘K** on a Mac) anywhere in the app to open **Search Arsenal**.

- With an empty field it lists your **Recent** searches and opened results. Choose **Clear recent** to forget them.
- Type at least two characters to see live results of every type, up to five per type.
- The first line, **Search … for “…”**, opens the full result page for the type chosen in the header.
- Use the arrow keys to choose and **Enter** to open.

Recent searches are kept in this browser only, up to eight entries.

## The Search page

[Search](/search) repeats the search form for keyboard and small screens, and adds:

- a **Repository** filter for artifact searches;
- **Advanced search**: by property, checksum, Maven coordinates, dates, archive entry or downloads;
- a link to the **AQL query** page.

The criteria stay in the page address, so you can bookmark or share a search. See [Searching artifacts](/docs/artifacts/search) and [AQL queries](/docs/artifacts/aql) for the details.

## Quick search on the native backend

The native header has one field, **Quick search**, with the hint *Find a path or SHA-256…*. Press **Enter** to open the [Artifacts](/) page with the matching files. That page also lets you switch between a file name search and a path or SHA-256 search; see [Files on the native backend](/docs/artifacts/native-registry).

## Browsing instead of searching

When you know the repository, browsing is often faster:

- [Artifacts](/artifacts) shows every repository you may read as a folder tree. Filter the list by name, class or package type.
- [Packages](/packages) lists packages by name with their latest version, across repositories.

See [Browsing repositories](/docs/artifacts/browsing).
