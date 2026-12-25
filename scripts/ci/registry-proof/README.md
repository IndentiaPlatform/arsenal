# Check Buildah registry cache reuse

These scripts test a single-stage image build and an isolated, authenticated registry. They do not provision repositories, create credentials or change CI settings. Supply a Buildah job with a private temporary `REGISTRY_AUTH_FILE` outside the build context and an already trusted registry certificate. Limit cache writers to trusted pipelines. Use a digest-pinned base image for repeatability.

The minimal context needs a Containerfile that installs dependencies in a separate `RUN update-ca-certificates && python -m pip …` instruction. Copy `ci/verify.py` in a later `COPY ci/verify.py /opt/proof/` instruction, then execute `RUN python /opt/proof/verify.py`. The program must validate the package download origins, import the dependencies and emit `ARSENAL_PROOF_OK` only after successful checks. Use the same context in all three jobs. The scripts use the GitLab job, pipeline and project IDs and ref slug supplied by the runner.

Run the shared script from each job with the corresponding mode.

```bash
bash scripts/ci/registry-proof/build.sh "$MODE" "$CONTEXT" "$BASE_IMAGE" "$IMAGE_NAME" "$CACHE_PREFIX"
```

| Mode | Assertions |
| --- | --- |
| `publish` | Read or populate the dependency cache. Upload `publish.digest` as a job artifact. |
| `reuse` | Download that artifact first. The dependency layer must come from the expected remote cache and the manifest digest must match. |
| `changed` | Download the same artifact first. The script edits the verification program in a private copy. Dependencies must come from cache, the source must rebuild, the digest must change and the new marker must run. |

Every job pulls its own publication by digest in a fresh store and runs the verification program. The cache path includes the project ID and ref slug. Set `REQUIRE_EXISTING_CACHE=1` on a subsequent pipeline to require cross-pipeline reuse even in the publish job. This is a strict acceptance check. HTTP 5xx messages or recovered retries fail the job.

Run the offline checks from this directory.

```bash
bash test.sh
bash simulate.sh
```

The simulation uses a fake Buildah CLI. To check a captured real log and two digest artifacts independently, use the cache repository name without a tag.

```bash
bash check.sh log reuse build.log "$CACHE_REPOSITORY"
bash check.sh healthy build.log
bash check.sh same publish.digest image.digest
```
