---
title: Metadata, checks and evaluations
description: What Arsenal reads from model files, which files the data-only check accepts, and how evaluation reports are attached.
order: 5
---

# Metadata, checks and evaluations

This page applies to the model hub on the native backend.

## Metadata

When a snapshot is imported or uploaded, Arsenal reads the model's configuration and weight file headers and shows what it finds in the review panel:

- architecture, data type, quantization and license, when the files state them;
- **Weight files**: the number of weight files;
- **tensor elements**: the total number of elements in the weight tensors.

The tensor element count comes from the file headers. It can differ from the number of trainable parameters a model card mentions.

## The data-only check

Every snapshot passes the check profile `data-only-v1`, shown under **Checks**. It accepts only data files and rejects the whole snapshot if any other file is present.

Accepted files:

| Kind | Extensions or names |
|---|---|
| Weights | `.safetensors`, `.gguf` |
| Configuration and text | `.json`, `.txt`, `.md`, `.yaml`, `.yml`, `.jinja` |
| Tokenizers | `.model`, `.tiktoken`, `merges.txt` |
| Images | `.png`, `.jpeg`, `.jpg`, `.webp` |
| Repository files | `.gitattributes`, `.gitignore`, `LICENSE`, `NOTICE` |

Pickle-based weights (such as `.bin`, `.pt`, `.ckpt`) and Python files are refused, even when safetensors versions of the same weights are also present. Import a model revision that only contains data files.

Arsenal also checks the structure of safetensors headers and the basic header of GGUF files.

> **Note:** Passing the check means the files are data in a known format. It does not mean the model is safe, licensed for your use or suited to a task. Arsenal never runs model code.

## Evaluation reports

Arsenal does not run benchmarks or evaluations, and has no benchmark screen. An evaluation tool runs elsewhere, stores its own report, and attaches the report's SHA-256 to the snapshot as evidence.

To attach a report by hand:

1. Open the snapshot. You need `write` on its repository, or be an administrator.
2. Open **Attach report**.
3. Enter a **Profile**: the name of the evaluation, for example `code-review-v1`.
4. Enter the **Report SHA-256**: 64 lowercase hexadecimal characters.
5. Choose **Add evidence**. The panel says **Evidence attached**.

Only the digest is stored, together with who attached it and when. Attaching the same report again for the same profile changes nothing. A snapshot holds at most 128 reports.

> **Note:** A report digest is a reference, not proof. It cannot release or revoke a model, and a released model is not approved for every task.
