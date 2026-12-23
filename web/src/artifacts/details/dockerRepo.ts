/**
 * The facts the details pane shows for a docker (container) repository:
 * where clients pull and push, how many images and tags it holds, and the
 * virtual repositories that serve it. Pure, so the addresses can be tested
 * without rendering.
 */
import type { RepositoryConfig, RepositoryConfigurations } from "../../api";
import { dockerConnectorOf, dockerRegistry, repoUrlFor } from "../../setmeup/model";

export type DockerRepoFacts = {
  /** `host[:port]` docker clients log in to. */
  registry: string;
  pull: string;
  /** Only for repositories that accept pushes (local, federated). */
  push?: string;
  /** Plain-HTTP connector: the docker daemon must list it as insecure. */
  insecure: boolean;
  images?: number;
  tags?: number;
  /** Virtual repositories this one is a member of. */
  groups: string[];
};

const count = (v: unknown) => (typeof v === "number" && Number.isFinite(v) && v >= 0 ? v : undefined);

export function dockerRepoFacts(
  config: RepositoryConfig,
  baseUrl: string,
  configurations?: RepositoryConfigurations,
): DockerRepoFacts {
  const { host, prefix, insecure } = dockerRegistry({
    baseUrl,
    repo: config.key,
    repoUrl: repoUrlFor(config, baseUrl),
    dockerConnector: dockerConnectorOf(config),
  });
  const image = `${prefix}/<image>:<tag>`;
  const stats = (config.dockerStats ?? {}) as { images?: unknown; tags?: unknown };
  const pushes = config.rclass === "local" || config.rclass === "federated";
  const groups = (configurations?.VIRTUAL ?? [])
    .filter((v) => Array.isArray(v.repositories) && v.repositories.includes(config.key))
    .map((v) => v.key)
    .sort();
  return {
    registry: host,
    pull: `docker pull ${image}`,
    push: pushes ? `docker push ${image}` : undefined,
    insecure,
    images: count(stats.images),
    tags: count(stats.tags),
    groups,
  };
}
