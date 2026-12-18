---
title: Properties
description: Add, change and remove key/value properties on files and folders, and use them in search.
order: 3
---

# Properties

Properties are key/value pairs on a file or folder, such as `build.name = payments` or `release.approved = true`. A key can have several values. Arsenal sets some properties itself when it indexes a file (for example `npm.name` or `docker.manifest`); you can add your own.

Properties exist on the compatibility backend. The native backend has no properties.

## View properties

1. Select a file or folder in [Artifacts](/artifacts).
2. Open the **Properties** tab in the details pane.

The tab lists every **Name** with its **Values**. Without properties it says **No properties are set on this item.**

## Add or change a property

You need **Annotate** permission on the repository.

1. In the **Properties** tab, choose **Add property**, or the pencil button next to an existing one (its tooltip reads *Edit* and the property name).
2. Enter the **Name**. A name cannot contain spaces, a backtick or any of these characters: `(` `)` `[` `]` `{` `}` `*` `+` `^` `$` `/` `~` `!` `@` `#` `%` `&` `<` `>` `;` `=` `,` `|` `\`.
3. Enter the **Values**, separated by commas.
4. On a folder, tick **Also apply to everything under this folder** to set the property on every item below it.
5. Choose **Save**.

## Delete a property

Choose the bin button next to the property (its tooltip reads *Delete* and the property name) and confirm with **Delete**. On a folder, tick **Also apply to everything under this folder** to remove it from every item below as well; otherwise it is removed from the folder only.

## Properties in a virtual repository

Items seen through a virtual repository show their properties read-only: *Properties of items in a virtual repository are read-only here; change them in the repository that stores the item.*

## Set properties on upload

The **Deploy…** dialog has a **Properties** block. Properties you enter there are set on every file you upload in that dialog. See [Upload, download and delete](/docs/artifacts/upload-download-delete).

## Search by property

Use **Advanced search** on the [Search](/search) page, tab **Property**: files and folders must have every listed property (key = value). See [Searching artifacts](/docs/artifacts/search). In AQL, properties are available in `items.find(...)` queries; see [AQL queries](/docs/artifacts/aql).
