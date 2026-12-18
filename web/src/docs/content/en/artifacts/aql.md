---
title: AQL queries
description: Query items, builds, archive entries and archives with AQL, the artifact query language, and read the results as a table or JSON.
order: 6
---

# AQL queries

AQL, the artifact query language, answers questions that the search forms cannot, such as "the 50 most recently changed jars in this repository with their sizes". It is available on the compatibility backend.

Open **AQL query** from the left rail (**AQL**), from the [Search](/search) page, or go to [/search/aql](/search/aql).

## Run a query

1. Type a query under **Query**, or pick one of the **Examples**: **Items**, **Builds**, **Archive entries** or **Archives**.
2. Choose **Run**, or press **Ctrl+Enter** (**Cmd+Enter** on a Mac).

Above the editor, **Domain:** shows which domain the query starts with. If it says *No known domain yet*, start the query with `items`, `builds`, `entries` or `archives`.

The query is stored in the page address (`?query=`), so you can bookmark or share it.

## Query structure

A query starts with a domain and `.find(...)` with a JSON filter. Add `.include()`, `.sort()`, `.offset()` and `.limit()` to shape the answer.

```text
items.find({"repo":"libs-release-local","name":{"$match":"*.jar"}})
  .include("repo","path","name","size","modified")
  .sort({"$desc":["modified"]})
  .limit(50)
```

The built-in examples:

| Domain | Example |
|---|---|
| Items | `items.find({"repo":"libs-release-local","name":{"$match":"*.jar"}}).include("repo","path","name","size","modified").sort({"$desc":["modified"]}).limit(50)` |
| Builds | `builds.find({"name":{"$match":"*"}}).include("name","number","created").sort({"$desc":["created"]}).limit(20)` |
| Archive entries | `entries.find({"name":{"$match":"*.class"}}).include("name","path").limit(50)` |
| Archives | `archives.find({"item.repo":"libs-release-local"}).limit(20)` |

Replace `libs-release-local` with one of your repository keys.

## Read the results

The answer appears under **Query results** with the range, for example *Results 1–50 of 312*.

- **Table** builds one column per returned field. Property lists appear as `key=value`, other nested values as compact JSON.
- **JSON** shows the raw answer, with zoom buttons.

Use `.offset()` and `.limit()` in the query to page through large answers on the server.

## Errors

**The query could not be run** means the server rejected the query; the server's message is shown below it. **No results** means the query ran but matched nothing you may read.

> **Note:** AQL respects your permissions. Results never include items you may not read, so two people can get different answers to the same query.
