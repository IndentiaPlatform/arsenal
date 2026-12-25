---
title: Upload from a Hugging Face client
description: Push model files to an Arsenal repository with the Hugging Face Python library, and what happens to them afterwards.
order: 4
---

# Upload from a Hugging Face client

Besides importing from a source, you can push model files straight into an Arsenal repository with the Hugging Face Python library. Each upload becomes a snapshot that waits for review, just like an import.

This page applies to the native backend only. On the compatibility backend, see [Hugging Face repositories](/docs/models/huggingface-repositories).

## Before you start

- You need an Arsenal account with `read` and `write` on the target repository. Use a dedicated account for automated uploads.
- The server operator must have set the public address of Arsenal for model uploads. If uploads fail with an error about upload addresses, ask your operator. See [Operations](/docs/operations/index).
- Turn off the Xet transfer protocol: set `HF_HUB_DISABLE_XET=1`. Arsenal supports the basic LFS transfer only.

## Configure the client

Keep the values in your environment. Load the token from your secrets manager instead of writing it to a file:

```sh
HF_ENDPOINT=https://arsenal.example.com/huggingface/models
HF_HUB_DISABLE_XET=1
HF_TOKEN=<login>:<api-key>
```

`HF_TOKEN` holds your Arsenal login and API key as `login:key`.

## Upload a folder

Save this as `upload.py`:

```python
from dotenv import load_dotenv
load_dotenv()
from huggingface_hub import HfApi

api = HfApi()
api.create_repo("team/model", private=True, exist_ok=True)
result = api.upload_folder(repo_id="team/model", folder_path="./weights")
print(result.oid)
```

Run it with the secrets injected:

```sh
python upload.py
```

The printed value is the commit of the new snapshot.

## What happens to an upload

- Every upload is a commit on `main` that starts from the latest released `main` snapshot. Unreleased uploads do not pile up; upload related files together in one commit.
- `upload_file` and `create_commit` work too, including deleting files from a model.
- The new snapshot appears on **Model hub** in state **review**. An administrator must release it before readers see it. See [Review and release](/docs/models/reviewing-and-releasing).
- The same data-only check as for imports applies. See [Metadata, checks and evaluations](/docs/models/metadata-and-evaluations).

## Limits

| Limit | Value |
|---|---|
| File sent inline in a commit | 1 MiB |
| Commit request | 32 MiB |
| Validity of a large-file upload link | 6 hours |

Large files go through the LFS upload links, so the inline limits only apply to small files such as configuration and tokenizer files.

> **Note:** Arsenal does not serve Git over HTTP for models, nor datasets or Spaces. Use the Python library as shown above.
