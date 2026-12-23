import { useEffect } from "react";
import { useQuery } from "@tanstack/react-query";
import { ExternalLink } from "lucide-react";
import { MetadataPanel, type MetadataField, type MetadataSection } from "@indentia/ui/ops/data";
import { Badge } from "@indentia/ui/primitives/badge";
import { buttonVariants } from "@indentia/ui/primitives/button";
import { ScrollArea } from "@indentia/ui/primitives/scroll-area";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { ApiError, artifactoryPaths, buildUrl, queries, type RepositorySummary } from "../api";
import { useProjectScope } from "../app/scope";
import { CopyButton } from "../components/CopyButton";
import { ErrorState, Loading } from "../components/State";
import { EvidenceTab } from "../evidence/EvidenceTab";
import { subjectEvidence } from "../evidence/queries";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { ItemActions, type ItemChange } from "./actions/ItemActions";
import { parentOf } from "./actions/model";
import { DeployButton } from "./deploy/DeployDialog";
import { SetMeUpButton } from "../setmeup/SetMeUpDialog";
import { familyOf, parseBaseUrl } from "../setmeup/model";
import { dockerRepoFacts } from "./details/dockerRepo";
import { cacheRepo, repoClass } from "./adapter";
import { BuildsTab } from "./details/BuildsTab";
import { LabelsTab, LayersTab, ManifestListTab, TagInfoTab, useDockerTag } from "./details/DockerTabs";
import { infoTabLabel, PackageInfoTab } from "./details/PackageInfoTab";
import { infoFormat, isManifestList, platformLabel, shortDigest } from "./details/packageModel";
import { GeneralTab } from "./details/GeneralTab";
import { PermissionsTab } from "./details/PermissionsTab";
import { PropertiesTab } from "./details/PropertiesTab";

const field = (label: string, value: string | undefined): MetadataField[] =>
  value ? [{ label, value }] : [];

function CopyPath({ text }: { text: string }) {
  const { t } = useI18n();
  return <CopyButton text={text} label={t("artifacts.details.copyPath")} copiedLabel={t("artifacts.details.copied")} />;
}

/**
 * The Docker section of a container repository's details: registry address,
 * pull and push commands, image and tag counts, and the virtual repositories
 * that serve it. `undefined` for other repositories or while loading.
 */
function useDockerSection(key: string, enabled: boolean): MetadataSection | undefined {
  const { t } = useI18n();
  const config = useQuery({ ...queries.repository(key), enabled });
  const configurations = useQuery({ ...queries.repositoryConfigurations(), enabled });
  const sysConfOptions = queries.systemConfiguration();
  // Preserve the `served()` gate from the query definition: an unsupported
  // system/configuration endpoint answers a Basic-auth 401 challenge, which
  // browsers turn into a login popup on the repository details page.
  const sysConf = useQuery({ ...sysConfOptions, enabled: enabled && sysConfOptions.enabled !== false });
  if (!enabled || !config.data) return undefined;
  const baseUrl = parseBaseUrl(sysConf.data) ?? window.location.origin;
  const facts = dockerRepoFacts(config.data, baseUrl, configurations.data);
  const number = (n: number | undefined) => (n === undefined ? undefined : n.toLocaleString());
  const code = (text: string) => <code className="break-all font-mono text-xs">{text}</code>;
  return {
    id: "docker",
    title: t("artifacts.docker.title"),
    fields: [
      { label: t("artifacts.docker.registry"), value: facts.registry, copyable: true },
      { label: t("artifacts.docker.pull"), value: code(facts.pull), copyable: true, copyValue: facts.pull },
      ...(facts.push
        ? [{ label: t("artifacts.docker.push"), value: code(facts.push), copyable: true, copyValue: facts.push }]
        : []),
      ...field(t("artifacts.docker.images"), number(facts.images)),
      ...field(t("artifacts.docker.tags"), number(facts.tags)),
      ...field(t("artifacts.docker.groups"), facts.groups.join(", ") || undefined),
      ...(facts.insecure ? field(t("artifacts.docker.insecure"), t("artifacts.docker.insecureHint")) : []),
    ],
  };
}

/**
 * Details pane of the artifact browser: the repository, and for a folder or
 * file the tabs General (facts, virtual repositories, checksums, dependency
 * declaration), Properties, the package-type info tab (PyPI, Debian, CRAN,
 * Helm, Conda files) or the container tag tabs (Tag info, Layers, Labels,
 * Manifest list), Effective permissions (admins), Builds (files) and Evidence
 * (stored files outside remote caches, task 8.7). Local and
 * federated repositories get a Deploy button for the folder being browsed.
 */
export function ItemDetails({
  repo,
  path,
  isFile,
  onFolder,
  onChanged,
}: {
  repo: RepositorySummary;
  /** Repository-relative path without leading or trailing slash. */
  path: string;
  isFile: boolean;
  /** The URL named a file that turned out to be a folder. */
  onFolder: () => void;
  /** An action changed the repository (copy, move, delete). */
  onChanged: (change: ItemChange) => void;
}) {
  const { t } = useI18n();
  const [project] = useProjectScope();
  const me = useQuery(queries.me());
  const isAdmin = me.data?.is_admin === true;
  const cls = repoClass(repo);
  const storageRepo = cls === "remote" ? cacheRepo(repo.key) : repo.key;
  // Container repositories are filled with `docker push`, not file uploads.
  const isDocker = familyOf(repo.packageType) === "docker";
  const dockerSection = useDockerSection(repo.key, isDocker);
  const item = useQuery({ ...queries.storage(storageRepo, path), enabled: isFile });
  const isFolder = isFile && item.data?.children !== undefined;
  useEffect(() => {
    if (isFolder) onFolder();
  }, [isFolder, onFolder]);

  const fullPath = path ? `${repo.key}/${path}` : repo.key;
  const repoSection: MetadataSection = {
    id: "repository",
    title: t("artifacts.details.repository"),
    fields: [
      { label: t("artifacts.details.key"), value: repo.key },
      { label: t("artifacts.details.class"), value: <Badge variant="secondary">{t(`artifacts.class.${cls}` as MessageKey)}</Badge> },
      { label: t("artifacts.details.packageType"), value: repo.packageType },
      ...field(t("artifacts.details.description"), repo.description),
      ...(cls === "remote" ? field(t("artifacts.details.upstream"), repo.url) : []),
    ],
  };

  const itemFields: MetadataField[] = [
    { label: t("artifacts.details.name"), value: path.split("/").pop() },
    { label: t("artifacts.details.path"), value: fullPath },
  ];
  if (cls === "remote" && isFile && !item.isPending) {
    itemFields.push({
      label: t("artifacts.details.cache"),
      value: item.data ? <Badge variant="success">{t("artifacts.details.cached")}</Badge> : <Badge variant="outline">{t("artifacts.uncached")}</Badge>,
    });
  }

  const notCached = cls === "remote" && item.error instanceof ApiError && item.error.status === 404;
  const ready = !isFile || !item.isPending;
  // Properties live on stored items: a folder, or a file that exists (cached, for remotes).
  const hasProps = !isFile || !!item.data;
  // Evidence sits on stored local (or virtual-resolved local) files, not on remote caches.
  const hasEvidence = isFile && !!item.data && !isFolder && cls !== "remote";
  const format = isFile && item.data ? infoFormat(repo.packageType, path) : undefined;
  const docker = useDockerTag({
    packageType: repo.packageType,
    repoKey: repo.key,
    storageRepo,
    path,
    isFile,
    fileStored: !!item.data,
  });
  const tagData = docker.tag ? docker.manifest.data : undefined;
  const image = tagData && !isManifestList(tagData.manifest) ? tagData.manifest : undefined;
  const list = tagData && isManifestList(tagData.manifest) ? tagData.manifest : undefined;
  const platforms = list?.manifests.map((m) => platformLabel(m.platform) || shortDigest(m.digest));
  return (
    <ScrollArea className="h-full">
      <section aria-label={t("artifacts.details")} className="flex flex-col gap-2 pb-3">
        <MetadataPanel sections={dockerSection ? [repoSection, dockerSection] : [repoSection]} />
        {isFile && item.isPending ? <Loading /> : null}
        {ready && !isFolder ? (
          <div className="flex flex-wrap gap-2 px-3">
            {(cls === "local" || cls === "federated") && !isDocker ? (
              <DeployButton repo={repo} folder={isFile ? parentOf(path) : path} onChanged={onChanged} />
            ) : null}
            <SetMeUpButton repo={repo.key} />
          </div>
        ) : null}
        {path && ready && !isFolder ? (
          <ItemActions
            key={`actions:${repo.key}/${path}`}
            repo={repo}
            storageRepo={storageRepo}
            path={path}
            isFile={isFile}
            stored={!isFile || !!item.data}
            isAdmin={isAdmin}
            dockerTag={docker.tag}
            platforms={platforms}
            onChanged={onChanged}
          />
        ) : null}
        {path && ready ? (
          <Tabs key={`${repo.key}/${path}`} defaultValue="general" className="px-1">
            <TabsList variant="line" aria-label={t("artifacts.tabs")}>
              <TabsTrigger value="general">{t("artifacts.tab.general")}</TabsTrigger>
              {hasProps ? <TabsTrigger value="properties">{t("artifacts.tab.properties")}</TabsTrigger> : null}
              {format ? <TabsTrigger value="package">{t(infoTabLabel(format))}</TabsTrigger> : null}
              {docker.tag ? <TabsTrigger value="tag">{t("artifacts.tab.tagInfo")}</TabsTrigger> : null}
              {image ? <TabsTrigger value="layers">{t("artifacts.tab.layers")}</TabsTrigger> : null}
              {image ? <TabsTrigger value="labels">{t("artifacts.tab.labels")}</TabsTrigger> : null}
              {list ? <TabsTrigger value="manifests">{t("artifacts.tab.manifestList")}</TabsTrigger> : null}
              {isAdmin ? <TabsTrigger value="permissions">{t("artifacts.tab.permissions")}</TabsTrigger> : null}
              {isFile && item.data ? <TabsTrigger value="builds">{t("artifacts.tab.builds")}</TabsTrigger> : null}
              {hasEvidence ? <TabsTrigger value="evidence">{t("evidence.tab")}</TabsTrigger> : null}
            </TabsList>
            <TabsContent value="general">
              <GeneralTab
                repoKey={repo.key}
                storageRepo={storageRepo}
                packageType={repo.packageType}
                path={path}
                isFile={isFile}
                item={item.data}
                isAdmin={isAdmin}
                extra={{ fields: itemFields, action: <CopyPath text={fullPath} /> }}
              />
            </TabsContent>
            {hasProps ? (
              <TabsContent value="properties">
                <PropertiesTab repo={storageRepo} path={path} isFolder={!isFile || isFolder} readOnly={cls === "virtual"} />
              </TabsContent>
            ) : null}
            {format ? (
              <TabsContent value="package">
                <PackageInfoTab format={format} repo={repo.key} storageRepo={storageRepo} path={path} />
              </TabsContent>
            ) : null}
            {docker.tag ? (
              <TabsContent value="tag">
                <TagInfoTab storageRepo={storageRepo} tag={docker.tag} />
              </TabsContent>
            ) : null}
            {docker.tag && image && tagData ? (
              <>
                <TabsContent value="layers">
                  <LayersTab storageRepo={storageRepo} tag={docker.tag} manifest={image} />
                </TabsContent>
                <TabsContent value="labels">
                  <LabelsTab storageRepo={storageRepo} tag={docker.tag} manifest={image} file={tagData.file} />
                </TabsContent>
              </>
            ) : null}
            {docker.tag && list ? (
              <TabsContent value="manifests">
                <ManifestListTab repoKey={repo.key} storageRepo={storageRepo} tag={docker.tag} list={list} />
              </TabsContent>
            ) : null}
            {isAdmin && me.data ? (
              <TabsContent value="permissions">
                <PermissionsTab repo={{ key: repo.key, cls }} path={path} currentUser={me.data.username} />
              </TabsContent>
            ) : null}
            {isFile && item.data ? (
              <TabsContent value="builds">
                <BuildsTab repo={repo.key} path={path} project={project} />
              </TabsContent>
            ) : null}
            {hasEvidence ? (
              <TabsContent value="evidence">
                <EvidenceTab
                  label={t("evidence.tab")}
                  isAdmin={isAdmin}
                  emptyHint={t("evidence.hint.artifact")}
                  sources={[{ query: subjectEvidence(storageRepo, path), subject: `${storageRepo}/${path}` }]}
                />
              </TabsContent>
            ) : null}
          </Tabs>
        ) : null}
        {notCached ? (
          <p className="px-3 text-xs text-muted-foreground">{t("artifacts.details.notCached")}</p>
        ) : isFile && item.isError ? (
          <div className="px-3">
            <ErrorState error={item.error} onRetry={() => item.refetch()} />
          </div>
        ) : null}
        <div className="px-3">
          <a
            href={buildUrl(artifactoryPaths.native(repo.key, isFile ? path.split("/").slice(0, -1).join("/") : path))}
            target="_blank"
            rel="noopener noreferrer"
            className={buttonVariants({ variant: "outline", size: "sm" })}
          >
            <ExternalLink aria-hidden="true" />
            {t("artifacts.native")}
            <span className="sr-only"> ({t("artifacts.native.hint")})</span>
          </a>
        </div>
      </section>
    </ScrollArea>
  );
}
