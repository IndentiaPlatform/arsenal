# Build and publish a container image

In the full registry, an instance administrator can start a Dockerfile build under **Builds → Container builds**, or enable **Build on Git push**. In Dutch these controls are **Containerimages bouwen** and **Bouwen bij een Git-push**. The build runs on an isolated GitLab runner. Arsenal checks the branch, requests the build, shows its progress and checks the published digest against its own OCI tag.

A build plan names one trusted GitLab project, protected branch, Dockerfile and hosted image. The image tag is the complete commit SHA. A different branch, Dockerfile or destination requires changing the plan and the runner policy. The standalone native workspace has a different API and does not provide this integration.

## Configure the source project

1. Use GitLab 18.1 or later for [pipeline inputs](https://docs.gitlab.com/api/pipelines/#create-a-new-pipeline). Protect the branch and require review for the Dockerfile, CI configuration and scripts. Anyone who can change these files on the protected branch can control a release build.
2. Assign a protected, ephemeral, isolated runner with the tag `arsenal-isolated`. Use a Buildah image with Bash, Git, tar, realpath and a CA bundle that trusts the registry. Pin the runner image by digest. Configure rootless Buildah where the executor supports it. Keep host runtime sockets and host directories out of the job.
3. Copy [the GitLab CI template](examples/registry-build.gitlab-ci.yml) into the source project as `.gitlab-ci.yml`. Copy [the build script](../scripts/ci/registry-build.sh) to `scripts/ci/registry-build.sh`. The template is a complete pipeline for a dedicated project. When merging it into existing CI, retain the input definitions, workflow name for Arsenal API requests, protected API rule, job name and digest artifact. Restrict the build job to Arsenal requests and preserve the rules for other pipelines.
4. Configure the following protected runner variables. Use a separate credential restricted to the intended hosted repository. Have your secret manager supply the credentials when the job starts. Never put tokens into Git, Docker build arguments or CI inputs.

| Variable | Example or purpose |
| --- | --- |
| `ARSENAL_BUILDAH_IMAGE` | Internal Buildah image reference pinned by digest |
| `ARSENAL_ALLOWED_PLAN` | `catalog` |
| `ARSENAL_ALLOWED_BRANCH` | `main` |
| `ARSENAL_ALLOWED_DOCKERFILE` | `ci/Dockerfile` |
| `ARSENAL_ALLOWED_IMAGE` | `docker-hosted/team/catalog` |
| `ARSENAL_REGISTRY` | `registry.example.org`, served over HTTPS with repository path routing |
| `ARSENAL_BUILD_USER` | Registry service account |
| `ARSENAL_BUILD_TOKEN` | Masked, protected write credential for that account |

The runner checks its allowlist and the commit before logging in. It creates a clean build context using Git archive, keeps registry authentication outside the context and pushes using an explicit auth file. The template builds a single platform and does not populate submodules or Git LFS objects. It keeps `image.digest` for 30 days. Adjust retention if operators need to check older builds.

## Configure the Arsenal server

Set `ARSENAL_IMAGE_GITLAB_URL` to the HTTPS origin, for example `https://gitlab.example.org`. Set `ARSENAL_IMAGE_BUILDS` to a JSON array, for example

```json
[
  {
    "key": "catalog",
    "project": 42,
    "branch": "main",
    "image": "docker-hosted/team/catalog",
    "dockerfile": "ci/Dockerfile"
  }
]
```

Use a unique plan key with a lowercase letter followed by up to 47 lowercase letters, digits or underscores. The image starts with a local repository key and omits the registry host and tag. Use the same values in the runner allowlist. An empty array disables all plans.

Supply these credentials on every API replica through the secret manager or the corresponding `_FILE` variables.

- `ARSENAL_IMAGE_GITLAB_TOKEN` authorizes GitLab calls. Its account must be able to read the configured projects, branches, pipelines, jobs and job artifacts and create pipelines on the protected branches. Restrict it to those projects.
- `ARSENAL_IMAGE_WEBHOOK_CATALOG` is optional. Its suffix is the uppercase plan key. Use a unique random value of at least 32 visible ASCII characters for each webhook. Only the server and the corresponding GitLab webhook need this value.

Restart the API replicas after changing the plan environment. Opening the build dialog reads the current protected head from GitLab. An administrator can now choose a plan and press **Build image**. A moved branch returns a conflict. Refresh and review the new commit before retrying.

## Enable Git push events

1. In GitLab, add a project webhook for push events. Use the URL shown in the Arsenal dialog, for example `https://registry.example.org/api/v1/registry-hooks/catalog`. Filter for the exact branch and keep TLS verification enabled.
2. Enter the matching secret in GitLab's webhook secret field. Never put it in the URL.
3. In Arsenal, enable **Build on Git push** for this plan. A change to the project, branch, image or Dockerfile requires fresh approval. Disable the switch before retiring the hook.

The webhook checks the GitLab event, secret, project ID, branch and commit. A distributed lease serializes submissions of one plan. Delivery retries reuse the existing GitLab pipeline for the same commit, including a failed one. An administrator can retry a failed, canceled or skipped build manually.

## Read the result

- **Published** means the named build job succeeded and the SHA-256 digest in its GitLab artifact matches the commit tag in Arsenal. Only this state shows a verified digest.
- **Publication unverified** means the pipeline succeeded but the digest check did not. Check the job name, artifact retention, GitLab access and local tag. Artifact redirects to a separate host are intentionally not followed. Configure GitLab to proxy artifact downloads through its own origin.
- **Failed** links to the GitLab pipeline. Check runner permissions, the protected branch, allowed destination, build output and registry push before retrying.
- The dialog shows the latest pipeline for the plan. GitLab keeps the full build history. A confirmed local image does not establish that replication to a second site has finished.

## API

| Method and path | Behavior |
| --- | --- |
| `GET /api/v1/registry-builds` | List configured plans without secrets |
| `GET /api/v1/registry-builds/{key}` | Read protected head, latest run, publication check and trigger state |
| `POST /api/v1/registry-builds/{key}` | Submit the exact head with `{"commit":"<full SHA>"}` |
| `PUT /api/v1/registry-builds/{key}/trigger` | Set `{"enabled":true}` or `{"enabled":false}` |
| `POST /api/v1/registry-hooks/{key}` | Receive an authenticated GitLab push event |

The first four operations require an unscoped instance administrator. The last requires the plan-specific webhook secret and returns no GitLab link or credentials.
