import type { ReactNode } from "react";
import { useQueries, useQuery, type UseQueryResult } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Link } from "react-router";
import { formatBytes } from "@indentia/ui/file-browser";
import { DataTable, MetadataPanel, type MetadataField } from "@indentia/ui/ops/data";
import { Badge } from "@indentia/ui/primitives/badge";
import { queries, type ImageManifest, type ManifestList } from "../../api";
import { useProjectScope, withScope } from "../../app/scope";
import { ErrorState, Loading } from "../../components/State";
import { useI18n } from "../../i18n/i18n";
import { artifactsUrl } from "../paths";
import {
  blobFile,
  digestManifestPath,
  dockerTagOf,
  imageLabels,
  imageSize,
  isManifestList,
  LIST_MANIFEST,
  MANIFEST,
  layerRows,
  platformLabel,
  shortDigest,
  type DockerTag,
  type LayerRow,
} from "./packageModel";

type ManifestQuery = UseQueryResult<queries.TagManifest>;
/** A tag and, when the selection is one, its manifest file name. */
export type TagRef = DockerTag & { manifest?: string };

/**
 * The container tag of the selection, if it is one: a stored `manifest.json`
 * or `list.manifest.json`, or a folder whose own listing holds one. The
 * listing settles it rather than the registry's tag list: that endpoint
 * speaks the registry protocol, which does not take the browser's session
 * (it answered 401), and a namespaced image (`team/app/1.0`) is not found
 * there under the name the folders give. Loads the tag's manifest.
 */
export function useDockerTag({
  packageType,
  storageRepo,
  path,
  isFile,
  fileStored,
}: {
  packageType: string;
  storageRepo: string;
  path: string;
  isFile: boolean;
  fileStored: boolean;
}): { tag?: TagRef; manifest: ManifestQuery; pending: boolean } {
  const candidate = path ? dockerTagOf(packageType, path, isFile) : undefined;
  const listing = useQuery({
    ...queries.storage(storageRepo, candidate?.folder ?? ""),
    enabled: !!candidate && !candidate.confirmed,
  });
  const files = new Set((listing.data?.children ?? []).filter((c) => !c.folder).map((c) => c.uri.replace(/^\//, "")));
  // The manifest the folder holds: a single image's, else a multi-arch tag's list.
  const found = files.has(MANIFEST) ? MANIFEST : files.has(LIST_MANIFEST) ? LIST_MANIFEST : undefined;
  const isTag = candidate ? (candidate.confirmed ? fileStored : !!found) : false;
  const tag: TagRef | undefined = isTag && candidate ? { ...candidate, manifest: candidate.manifest ?? found } : undefined;
  const manifest = useQuery({
    ...queries.dockerManifest(storageRepo, tag?.folder ?? "", tag?.manifest),
    enabled: isTag,
  });
  // Still finding out whether the path is a tag, or what its manifest holds.
  const pending = !!candidate && ((!candidate.confirmed && listing.isPending) || (isTag && manifest.isPending));
  return { tag, manifest, pending };
}

const mono = (v: string, title = v) => (
  <span className="font-mono break-all" title={title}>
    {v}
  </span>
);
const fieldOf = (label: string, value: ReactNode | undefined): MetadataField[] =>
  value === undefined || value === "" ? [] : [{ label, value }];
const firstProp = (props: Record<string, string[]> | undefined, key: string) => props?.[key]?.[0];

/** Config blob of an image manifest, read from the tag folder. */
function useImageConfig(storageRepo: string, tag: DockerTag, manifest?: ImageManifest) {
  const digest = manifest?.config?.digest;
  return useQuery({
    ...queries.dockerConfig(storageRepo, `${tag.folder}/${blobFile(digest ?? "")}`),
    enabled: !!digest,
  });
}

export function TagInfoTab({ storageRepo, tag }: { storageRepo: string; tag: TagRef }) {
  const { t } = useI18n();
  // Own observer (same cache entry as the parent's): this tab reads states the parent does not.
  const manifest = useQuery(queries.dockerManifest(storageRepo, tag.folder, tag.manifest));
  const data = manifest.data;
  const image = data && !isManifestList(data.manifest) ? data.manifest : undefined;
  const props = useQuery({ ...queries.properties(storageRepo, `${tag.folder}/${data?.file ?? ""}`), enabled: !!data });
  const config = useImageConfig(storageRepo, tag, image);

  let body: ReactNode;
  if (manifest.isPending) body = <Loading />;
  else if (manifest.isError) body = <ErrorState error={manifest.error} onRetry={() => manifest.refetch()} />;
  else {
    const m = manifest.data.manifest;
    const p = props.data;
    const digest = firstProp(p, "docker.manifest.digest") ?? (firstProp(p, "sha256") ? `sha256:${firstProp(p, "sha256")}` : undefined);
    const os = config.data?.os ?? firstProp(p, "docker.os");
    const arch = config.data?.architecture ?? firstProp(p, "docker.architecture");
    const fields: MetadataField[] = [
      { label: t("artifacts.docker.tag"), value: tag.tag },
      { label: t("artifacts.docker.image"), value: tag.image },
      digest
        ? { label: t("artifacts.docker.digest"), value: mono(digest), copyable: true, copyValue: digest }
        : { label: t("artifacts.docker.digest"), value: props.isPending ? t("common.loading") : "—" },
      ...fieldOf(t("artifacts.docker.mediaType"), m.mediaType ?? firstProp(p, "docker.manifest.type")),
      ...(isManifestList(m)
        ? [{ label: t("artifacts.docker.platforms"), value: String(m.manifests.length) }]
        : [
            ...fieldOf(t("artifacts.docker.platform"), platformLabel({ os, architecture: arch })),
            { label: t("artifacts.docker.totalSize"), value: formatBytes(imageSize(m)) },
            { label: t("artifacts.docker.labelCount"), value: config.isPending && !p ? t("common.loading") : String(imageLabels(config.data, p).length) },
          ]),
    ];
    body = (
      <>
        <MetadataPanel sections={[{ id: "tag", title: `${tag.image}:${tag.tag}`, fields }]} />
        {props.isError ? <ErrorState error={props.error} onRetry={() => props.refetch()} /> : null}
      </>
    );
  }
  return (
    <section aria-label={t("artifacts.tab.tagInfo")} className="flex flex-col gap-3">
      {body}
    </section>
  );
}

export function LayersTab({ storageRepo, tag, manifest }: { storageRepo: string; tag: DockerTag; manifest: ImageManifest }) {
  const { t } = useI18n();
  const config = useImageConfig(storageRepo, tag, manifest);
  const columns: ColumnDef<LayerRow, unknown>[] = [
    { accessorKey: "index", header: "#", meta: { align: "right" } },
    { accessorKey: "id", header: t("artifacts.docker.layerId"), cell: ({ row }) => (row.original.id ? mono(row.original.id, row.original.digest) : "—") },
    {
      accessorKey: "size",
      header: t("artifacts.docker.size"),
      meta: { align: "right" },
      cell: ({ row }) => (row.original.size !== undefined ? formatBytes(row.original.size) : "—"),
    },
    {
      accessorKey: "created",
      header: t("artifacts.docker.created"),
      cell: ({ row }) => (row.original.created ? new Date(row.original.created).toLocaleString() : "—"),
    },
    {
      accessorKey: "command",
      header: t("artifacts.docker.command"),
      cell: ({ row }) => (row.original.command ? <code className="text-xs break-all whitespace-pre-wrap">{row.original.command}</code> : "—"),
    },
    {
      accessorKey: "digest",
      header: t("artifacts.docker.digest"),
      cell: ({ row }) => (row.original.digest ? mono(row.original.digest) : "—"),
    },
  ];
  return (
    <section aria-label={t("artifacts.tab.layers")} className="flex flex-col gap-3">
      {config.isPending && manifest.config?.digest ? <Loading /> : null}
      {config.isError ? (
        <>
          <p className="text-xs text-muted-foreground">{t("artifacts.docker.configMissing")}</p>
          <ErrorState error={config.error} onRetry={() => config.refetch()} />
        </>
      ) : null}
      {!config.isPending || !manifest.config?.digest ? (
        <DataTable
          columns={columns}
          data={layerRows(manifest, config.data)}
          getRowId={(r) => String(r.index)}
          density="compact"
          emptyLabel={t("artifacts.docker.layersEmpty")}
        />
      ) : null}
    </section>
  );
}

export function LabelsTab({ storageRepo, tag, manifest, file }: { storageRepo: string; tag: DockerTag; manifest: ImageManifest; file: string }) {
  const { t } = useI18n();
  const config = useImageConfig(storageRepo, tag, manifest);
  const props = useQuery(queries.properties(storageRepo, `${tag.folder}/${file}`));
  const columns: ColumnDef<{ key: string; value: string }, unknown>[] = [
    { accessorKey: "key", header: t("artifacts.docker.label"), cell: ({ row }) => mono(row.original.key) },
    { accessorKey: "value", header: t("artifacts.docker.value"), cell: ({ row }) => <span className="break-all">{row.original.value}</span> },
  ];
  const pending = (config.isPending && !!manifest.config?.digest) || props.isPending;
  // Labels come from the config; the `docker.label.*` properties stand in when it cannot be read.
  const error = config.isError && props.isError ? config.error : !config.data && props.isError ? props.error : undefined;
  return (
    <section aria-label={t("artifacts.tab.labels")} className="flex flex-col gap-3">
      {pending ? (
        <Loading />
      ) : error ? (
        <ErrorState
          error={error}
          onRetry={() => {
            void config.refetch();
            void props.refetch();
          }}
        />
      ) : (
        <DataTable
          columns={columns}
          data={imageLabels(config.data, props.data)}
          getRowId={(r) => r.key}
          density="compact"
          emptyLabel={t("artifacts.docker.labelsEmpty")}
        />
      )}
    </section>
  );
}

type PlatformRow = {
  digest: string;
  platform: string;
  size?: number;
  /** `undefined` while the check runs. */
  stored?: boolean;
};

export function ManifestListTab({ repoKey, storageRepo, tag, list }: { repoKey: string; storageRepo: string; tag: DockerTag; list: ManifestList }) {
  const { t } = useI18n();
  const [project] = useProjectScope();
  // A sub-manifest is stored when its `manifest.json` carries the properties every stored manifest gets (REQ-OCI-039).
  const checks = useQueries({
    queries: list.manifests.map((m) => queries.properties(storageRepo, digestManifestPath(tag.image, m.digest))),
  });
  const rows: PlatformRow[] = list.manifests.map((m, i) => ({
    digest: m.digest,
    platform: platformLabel(m.platform) || t("artifacts.docker.unknownPlatform"),
    size: m.size,
    stored: checks[i]?.data ? Object.keys(checks[i].data).length > 0 : undefined,
  }));
  const failed = checks.find((c) => c.isError);
  const muted = (r: PlatformRow, node: ReactNode) => <span className={r.stored === false ? "text-muted-foreground opacity-60" : undefined}>{node}</span>;
  const columns: ColumnDef<PlatformRow, unknown>[] = [
    {
      accessorKey: "platform",
      header: t("artifacts.docker.platform"),
      cell: ({ row: { original: r } }) =>
        r.stored ? (
          <Link
            className="text-primary hover:underline"
            to={withScope(artifactsUrl(repoKey, digestManifestPath(tag.image, r.digest), false), project)}
          >
            {r.platform}
          </Link>
        ) : (
          muted(r, r.platform)
        ),
    },
    { accessorKey: "digest", header: t("artifacts.docker.digest"), cell: ({ row: { original: r } }) => muted(r, mono(shortDigest(r.digest), r.digest)) },
    {
      accessorKey: "size",
      header: t("artifacts.docker.size"),
      meta: { align: "right" },
      cell: ({ row: { original: r } }) => muted(r, r.size !== undefined ? formatBytes(r.size) : "—"),
    },
    {
      id: "stored",
      header: t("artifacts.docker.status"),
      cell: ({ row: { original: r } }) =>
        r.stored === undefined ? (
          <span className="text-muted-foreground">…</span>
        ) : r.stored ? (
          <Badge variant="success">{t("artifacts.docker.stored")}</Badge>
        ) : (
          <Badge variant="outline">{t("artifacts.docker.missing")}</Badge>
        ),
    },
  ];
  return (
    <section aria-label={t("artifacts.tab.manifestList")} className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("artifacts.docker.listHint")}</p>
      {failed ? <ErrorState error={failed.error} onRetry={() => checks.forEach((c) => c.isError && void c.refetch())} /> : null}
      <DataTable columns={columns} data={rows} getRowId={(r) => r.digest} density="compact" emptyLabel={t("artifacts.docker.listEmpty")} />
    </section>
  );
}
