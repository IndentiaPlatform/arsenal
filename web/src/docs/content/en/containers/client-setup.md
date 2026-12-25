---
title: "Client setup: log in, push and pull"
description: Log in with podman, docker or skopeo and push or pull images by tag or digest.
order: 3
---

# Client setup: log in, push and pull

The registry speaks the OCI Distribution API under `/v2/` on the same host as the web app. Any client that supports that API and basic authentication can use it.

> **Note:** Arsenal's own integration tests exercise skopeo and raw registry calls, and the web app shows podman commands. Other OCI clients use the same API, but they are not covered by Arsenal's tests.

## Before you start

You need:

- the registry host, which is the host name of the web app (`<registry-host>` below),
- an account name and its account key, issued by an operator (see [Administration](/docs/administration/index)),
- a repository that already exists, with at least **Read** access to pull or **Write** access to push.

Arsenal does not create a repository on first push. A push to an unknown repository fails with `404`.

> **Note:** Registry clients authenticate with the account key over basic authentication. Arsenal does not offer a token service, so accounts that only sign in through an identity provider cannot log in with a client. Ask an operator for an account with a key for CI and command-line use.

## Log in

Pass the key on standard input so it does not end up in your shell history.

```sh
printf '%s' "$ARSENAL_KEY" | podman login <registry-host> --username <account> --password-stdin
```

```sh
printf '%s' "$ARSENAL_KEY" | docker login <registry-host> --username <account> --password-stdin
```

```sh
printf '%s' "$ARSENAL_KEY" | skopeo login <registry-host> --username <account> --password-stdin
```

A wrong account or key gives `401 UNAUTHORIZED`. The registry answers with a `Basic realm="Arsenal"` challenge.

## Push an image

Tag the local image with the full reference, then push it.

```sh
podman tag localhost/api:latest <registry-host>/<org>/<repo>:1.4.0
podman push <registry-host>/<org>/<repo>:1.4.0
```

With docker:

```sh
docker tag api:latest <registry-host>/<org>/<repo>:1.4.0
docker push <registry-host>/<org>/<repo>:1.4.0
```

A push needs **Write** access, and the repository must not be read only, archived or a mirror destination. Otherwise the push fails with `403 DENIED`.

What Arsenal checks on a push:

- Every layer is hashed on upload. A digest that does not match the content is refused with `400 DIGEST_INVALID`.
- A manifest is accepted only if its config and all layers were uploaded to the same repository with the same sizes.
- Accepted manifest types are the OCI image manifest and index, and the Docker schema 2 manifest and manifest list. Other types are refused with `415`.
- A push to a protected tag is refused with `409 CONFLICT`.

Uploads can be resumed. A client can send a layer in chunks, ask for the current upload offset and continue from there. An upload session belongs to the account that started it.

Cross-repository blob mounting is not offered. When a client asks for a mount, Arsenal starts a normal upload and the client uploads the layer.

## Pull an image

Pull by tag:

```sh
podman pull <registry-host>/<org>/<repo>:<tag>
```

Pull by digest, which always gives exactly the same image:

```sh
podman pull <registry-host>/<org>/<repo>@sha256:<digest>
```

You find the digest on the **Tags** and **Images** tabs, where you can also copy a ready-made pull command. Expired tags cannot be pulled; their images remain available by digest.

Copy an image to a local directory with skopeo:

```sh
skopeo copy docker://<registry-host>/<org>/<repo>:<tag> dir:./image
```

Copy it back into another repository and keep the digests:

```sh
skopeo copy --preserve-digests dir:./image docker://<registry-host>/<org>/<other-repo>:<tag>
```

To copy an image between repositories of the same organization without a client, use **Copy to** in the web app. See [Images and copying](/docs/containers/images#copy-an-image-to-another-repository).

## Multi-platform images

Arsenal stores image indexes (multi-platform images) as well as single manifests. Push every platform image to the repository first, then the index that lists them. An index that refers to a manifest not yet in the repository is refused.

```sh
podman build --platform linux/amd64,linux/arm64 --manifest <registry-host>/<org>/<repo>:2.0 .
podman manifest push --all <registry-host>/<org>/<repo>:2.0
```

`--all` pushes the platform images before the index, which is the order Arsenal needs.

The web app shows an index with the platforms of its children, and links to each child manifest.

## Attached artifacts and referrers

A manifest with a `subject` field, such as a signature, SBOM or attestation, is stored as an attachment of the image it points to. The subject must already be in the same repository.

Clients can list attachments through the referrers API:

```sh
curl -u <account>:"$ARSENAL_KEY" https://<registry-host>/v2/<org>/<repo>/referrers/sha256:<digest>
```

The answer lists every manifest whose subject is that digest. Filtering by `artifactType` is not supported. Arsenal does not send the `OCI-Subject` header on push, so some clients also keep a fallback tag named `sha256-<digest>`.

> **Warning:** Arsenal stores signatures and attestations as ordinary artifacts. It never verifies them. See [Not available](/docs/containers/not-available).

## List repositories and tags

```sh
curl -u <account>:"$ARSENAL_KEY" "https://<registry-host>/v2/_catalog?n=100"
curl -u <account>:"$ARSENAL_KEY" "https://<registry-host>/v2/<org>/<repo>/tags/list"
```

The catalog lists only repositories you can read. The tag list leaves out expired tags. Both support `n` (page size) and `last` (continue after this name). Arsenal does not send a `Link` header; ask for the next page with `last` set to the final name you received.

## Delete a tag from a client

The registry accepts a delete for a tag reference:

```sh
curl -u <account>:"$ARSENAL_KEY" -X DELETE https://<registry-host>/v2/<org>/<repo>/manifests/<tag>
```

Deleting by digest is not supported and returns `405`. Some clients, such as `skopeo delete`, delete by digest and therefore fail. Delete tags in the web app instead; see [Tags](/docs/containers/tags).

## Limits

| Item | Limit |
| --- | --- |
| One layer or blob | 1 GiB |
| One manifest | 4 MiB |
| Labels of one image | 64 KiB in total |
| Tag name | 128 characters: letters, digits, `.`, `_`, `-`; not starting with `.` or `-` |
| Image name | Exactly `<org>/<repo>` |

The organization quota also applies; see [Storage and quotas](/docs/containers/storage-and-quotas). For the error codes a client can show, see [Registry errors](/docs/containers/errors).
