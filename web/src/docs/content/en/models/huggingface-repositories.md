---
title: Hugging Face repositories
description: Proxy, host and download models through a Hugging Face repository on the compatibility backend.
order: 6
---

# Hugging Face repositories

The compatibility backend has no model hub. It can instead hold models in repositories of the package type `huggingface`, which speak enough of the Hugging Face Hub API for the `hf` command, the `huggingface_hub` library and libraries built on it, such as `transformers`.

There are three kinds:

| Kind | What it does |
|---|---|
| Remote | Proxies `https://huggingface.co` (or another hub). Files are fetched on first use and served from the cache afterwards. |
| Local | Holds models you upload yourself. |
| Virtual | Groups local and remote repositories, for file downloads only. |

There is no review or release step here: a file is available as soon as it is cached or uploaded.

## Create the repository

The **New repository** form in the web app does not offer the Hugging Face package type. An administrator creates the repository through the API instead. See the [API reference](/docs/reference/api) and [Administration](/docs/administration/index).

For a remote, use the hub's bare address, such as `https://huggingface.co`, without a path.

> **Note:** For gated or private models on the hub, the remote repository needs its own hub token, set by an administrator. The token you send to Arsenal is never passed on. Everyone who can read the remote can then download what that hub token can see, so restrict who may read it.

## Download models

Point the client at the repository, including `/huggingface/` and the repository key, with no trailing slash:

```sh
export HF_ENDPOINT=https://arsenal.example.com/huggingface/hf-remote
bws run -- hf download sentence-transformers/all-MiniLM-L6-v2
```

`HF_TOKEN` must hold an Arsenal API token, not a token from huggingface.co. A token with read access is enough. For a public repository you can leave it unset.

> **Note:** Do not leave a huggingface.co token in `HF_TOKEN`, or in the cache file from an earlier `hf auth login`, while `HF_ENDPOINT` points at Arsenal. The client sends it to Arsenal, which refuses it.

In Python:

```python
from huggingface_hub import hf_hub_download, snapshot_download

path = hf_hub_download("gpt2", "config.json")
local_dir = snapshot_download("sentence-transformers/all-MiniLM-L6-v2", revision="main")
```

## Upload to a local repository

The Hub's commit API is not available, so `upload_file`, `upload_folder` and `create_commit` do not work here. Upload one file at a time with Arsenal's own route, naming the file in the `X-Filename` header:

```sh
bws run -- sh -c 'curl -fS -X POST \
  -H "Authorization: Bearer $ARSENAL_TOKEN" \
  -H "X-Filename: config.json" \
  --data-binary @config.json \
  https://arsenal.example.com/huggingface/hf-local/api/models/my-org/my-model/upload/main'
```

- The token needs write permission on the repository.
- A file is at most 10 GiB unless the operator changed the limit.
- A file cannot be replaced: uploading to a path that already holds a file fails with a conflict.
- Upload every file of a revision to that revision.

Uploaded pickle, safetensors and GGUF files are checked by the model-file scanner. Files fetched by a remote are not scanned yet. See [Supply chain](/docs/supply-chain/index).

## Limitations

- Models only. Datasets and Spaces do not work through `HF_ENDPOINT`.
- No Hub search or account calls. Listing models returns only what the repository holds; a remote returns an empty list.
- A virtual repository serves downloads of named files only. `hf download` and `snapshot_download` fail on it, because they first ask for model information. Point them at the local or remote repository directly.
- If a client tries the Xet transfer protocol and fails, set `HF_HUB_DISABLE_XET=1`.
