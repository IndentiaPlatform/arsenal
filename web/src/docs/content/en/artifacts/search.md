---
title: Searching artifacts
description: Find artifacts by name or path pattern, in plain language, and by property, checksum, Maven coordinates, dates, archive entry or usage with advanced search.
order: 5
---

# Searching artifacts

This page covers the [Search](/search) page of the compatibility backend. For the header search and the **Ctrl K** palette see [Finding things](/docs/getting-started/finding-things); for the native backend see [Files on the native backend](/docs/artifacts/native-registry).

Every search only returns what you may read, and respects the header **Project scope**.

## Search by name

1. Open [Search](/search), or type in the header search with **Artifacts** chosen.
2. Under **Search for**, enter a name. `*` matches any characters, `?` one character. A word without wildcards matches any name that contains it: `core` finds `core-1.2.jar` and `libcore.so`.
3. Optionally choose a **Repository**, or keep **Search all repositories**.
4. Choose **Search**.

The results show **Name**, **Path**, **Repository**, **Size** and **Modified**, 25 per page. Per row you can open the item in the repository browser or download it.

## Search a path pattern

To search by path inside one repository, write `repository:path`:

```text
libs-release-local:com/acme/**/*.jar
```

`**` matches any number of folders. A path pattern always searches one repository: name it before the colon, or choose it in the **Repository** filter. The results of a pattern search show paths only; sizes and dates are in the repository browser.

## Ask in plain language

For artifacts, **Search by** offers **Name** and **Natural language**. With **Natural language** you describe what you are looking for in English or Dutch, for example:

```text
python packages larger than 10 MB from last week
artifacts in repo libs-release without downloads
10 largest jars since 1 november
```

Arsenal reads the question with fixed rules in your browser; no language model is involved. It recognises format, repository, size, dates, uploader, properties, license, tags, downloads, sort order and a maximum number of results. Other words are searched for in names and paths.

While you type, **Understood as:** shows how the question was read. **Examples:** lists questions you can run with one click. In the results, each recognised criterion is a chip; removing a chip removes those words from the question.

- **Open in advanced search** opens the same criteria in the advanced search, when they fit one of its tabs.
- **Edit as AQL query** opens them as a query in the [AQL editor](/docs/artifacts/aql).

Without a maximum in the question, the results are capped and the page says so. Make the question more specific to see others. If nothing was recognised, the page says **Question not understood**.

## Advanced search

Choose **Advanced search** on the Search page to search by other criteria. Pick a tab under **Search by**, fill in the fields and search. The criteria are kept in the page address, so you can share the search. The chips under **Criteria:** show what is active; remove one with its cross, or choose **Clear criteria**.

| Tab | Finds | Fields |
|---|---|---|
| **Property** | Files and folders that have every listed property. | A **Key** and **Value** per property; **Add property** for more. Each key once. |
| **Checksum** | Files with a given checksum. | **Algorithm** (MD5, SHA-1 or SHA-256) and the hexadecimal **Checksum**. A SHA-1 search also lists the builds that used the file under **Used by builds**. Tick **Only files whose uploaded checksum does not match** to list files where the client's checksum differs from the one the server calculated. |
| **Coordinates** | Maven-style artifacts. | **Group**, **Artifact**, **Version**, **Classifier**. Fill in a group or an artifact; the others narrow the search. Wildcards allowed. |
| **Dates** | Files created, modified or last downloaded in a period. | **Date** (**Created**, **Modified** or **Last downloaded**), **From** and **To**. |
| **Archive entry** | Archives that contain a given entry. | **Entry name**, for example `*Main.class`. Searches inside jar, war and zip archives. |
| **Usage** | Files nobody downloaded since a date. | **Not downloaded since**. Files never downloaded are included. |

An advanced search can be narrowed to one repository with the **Repository** filter.

## Search other things

The same page searches **Packages**, **Builds** and **Release bundles**: choose the type under **Search in**. Results link to the package, build or release bundle page.

## When there are no results

| Message | What it means |
|---|---|
| **Nothing matches "…" in Artifacts.** | No file you may read matches. Try wildcards, or another repository. |
| **No repository to search** | The project scope has no repositories, or the chosen repository is not part of the project. Pick another project or repository. |
| **A path pattern searches one repository: …** | You used a path pattern without naming a repository. |

For questions these forms cannot answer, write an [AQL query](/docs/artifacts/aql).
