import { useState, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { formatBytes } from "@indentia/ui/file-browser";
import { CodeBlock } from "@indentia/ui/ops/agentic";
import { MetadataPanel, type MetadataField, type MetadataSection } from "@indentia/ui/ops/data";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { Tooltip, TooltipContent, TooltipTrigger } from "@indentia/ui/primitives/tooltip";
import { artifactory, queries, type StorageItem } from "../../api";
import { ErrorState } from "../../components/State";
import { useI18n } from "../../i18n/i18n";
import type { MessageKey } from "../../i18n/messages";
import { BUILD_TOOLS, checksumState, dependencySnippet, mavenCoordinates, virtualsIncluding, type BuildTool } from "./model";

type T = (k: MessageKey, vars?: Record<string, string | number>) => string;

const field = (label: string, value: string | undefined): MetadataField[] => (value ? [{ label, value }] : []);
const date = (v?: string | number) => (v === undefined || v === "" ? undefined : new Date(v).toLocaleString());

const TOOL_LABEL: Record<BuildTool, string> = { maven: "Maven", gradle: "Gradle", ivy: "Ivy", sbt: "SBT" };

function itemFields(item: StorageItem, t: T): MetadataField[] {
  return [
    ...field(t("artifacts.details.size"), item.size !== undefined ? formatBytes(Number(item.size)) : undefined),
    ...field(t("artifacts.details.created"), date(item.created)),
    ...field(t("artifacts.details.createdBy"), item.createdBy),
    ...field(t("artifacts.details.modified"), date(item.lastModified)),
    ...field(t("artifacts.details.modifiedBy"), item.modifiedBy),
    ...field(t("artifacts.details.mimeType"), item.mimeType),
  ];
}

function checksumSection(
  item: StorageItem,
  t: T,
  calculate: { allowed: boolean; pending: boolean; run: () => void },
): MetadataSection {
  const sums = item.checksums ?? {};
  const state = checksumState(item.checksums, item.originalChecksums);
  const sum = (label: string, value: string | undefined): MetadataField =>
    value
      ? { label, value: <span className="font-mono" title={value}>{value}</span>, copyable: true, copyValue: value }
      : { label, value: <span className="text-muted-foreground">{t("artifacts.checksums.notCalculated")}</span> };
  const fields = [sum("SHA-1", sums.sha1), sum("SHA-256", sums.sha256), sum("MD5", sums.md5)];
  const badge =
    state === "mismatch" ? (
      <Tooltip>
        <TooltipTrigger asChild>
          <Badge variant="destructive" tabIndex={0}>
            {t("artifacts.checksums.mismatch")}
          </Badge>
        </TooltipTrigger>
        <TooltipContent>{t("artifacts.checksums.mismatchHint")}</TooltipContent>
      </Tooltip>
    ) : state === "match" ? (
      <Badge variant="success">{t("artifacts.checksums.match")}</Badge>
    ) : null;
  return {
    id: "checksums",
    title: t("artifacts.checksums"),
    fields,
    action: (
      <span className="flex items-center gap-1">
        {badge}
        {!sums.sha256 && calculate.allowed ? (
          <Button type="button" variant="outline" size="xs" disabled={calculate.pending} onClick={calculate.run}>
            {calculate.pending ? t("artifacts.checksums.calculating") : t("artifacts.checksums.calculate")}
          </Button>
        ) : null}
      </span>
    ),
  };
}

function DependencyDeclaration({ packageType, path }: { packageType: string; path: string }) {
  const { t } = useI18n();
  const coords = mavenCoordinates(packageType, path);
  if (!coords) return null;
  return (
    <section aria-label={t("artifacts.dependency")} className="flex flex-col gap-1.5 rounded-md border px-3 py-2.5">
      <h3 className="text-[11px] font-semibold uppercase tracking-wide text-muted-foreground">{t("artifacts.dependency")}</h3>
      <Tabs defaultValue="maven">
        <TabsList variant="line" aria-label={t("artifacts.dependency.tools")}>
          {BUILD_TOOLS.map((tool) => (
            <TabsTrigger key={tool} value={tool}>
              {TOOL_LABEL[tool]}
            </TabsTrigger>
          ))}
        </TabsList>
        {BUILD_TOOLS.map((tool) => (
          <TabsContent key={tool} value={tool}>
            <CodeBlock code={dependencySnippet(tool, coords)} language={TOOL_LABEL[tool]} />
          </TabsContent>
        ))}
      </Tabs>
    </section>
  );
}

/**
 * General tab of a folder or file: item facts, download statistics, the
 * virtual repositories that include it, checksums and (Maven-style files)
 * the dependency declaration.
 */
export function GeneralTab({
  repoKey,
  storageRepo,
  packageType,
  path,
  isFile,
  item,
  isAdmin,
  extra,
}: {
  repoKey: string;
  /** Where the bytes are stored (`<remote>-cache` for remotes). */
  storageRepo: string;
  packageType: string;
  path: string;
  isFile: boolean;
  item?: StorageItem;
  isAdmin: boolean;
  /** Fields the host adds to the item section (name, path, cache state). */
  extra: { fields: MetadataField[]; action: ReactNode };
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const stats = useQuery({ ...queries.stats(storageRepo, path), enabled: isFile && Boolean(item) });
  const virtuals = useQuery(queries.virtualConfigs());
  const [calcError, setCalcError] = useState<unknown>(null);
  const calc = useMutation({
    mutationFn: () => artifactory.calculateSha256(storageRepo, path),
    onMutate: () => setCalcError(null),
    onError: setCalcError,
    onSuccess: () => client.invalidateQueries({ queryKey: queries.keys.storage(storageRepo, path) }),
  });

  const fields = [...extra.fields];
  if (isFile && item) fields.push(...itemFields(item, t));
  if (stats.data) {
    fields.push({ label: t("artifacts.details.downloads"), value: String(stats.data.downloadCount ?? 0) });
    fields.push(...field(t("artifacts.details.lastDownloaded"), stats.data.lastDownloaded ? date(stats.data.lastDownloaded) : undefined));
    fields.push(...field(t("artifacts.details.lastDownloadedBy"), stats.data.lastDownloadedBy));
  }
  const included = virtuals.data ? virtualsIncluding(virtuals.data, repoKey, path) : [];
  const sections: MetadataSection[] = [
    { id: "item", title: t("artifacts.details.item"), fields, action: extra.action },
    {
      id: "virtuals",
      title: t("artifacts.details.virtuals"),
      fields: included.map((key) => ({ label: key, value: <Badge variant="secondary">{t("artifacts.class.virtual")}</Badge> })),
      emptyState: virtuals.isPending
        ? t("common.loading")
        : virtuals.isError
          ? t("artifacts.details.virtuals.error")
          : t("artifacts.details.virtuals.none"),
    },
  ];
  if (isFile && item) {
    sections.push(checksumSection(item, t, { allowed: isAdmin, pending: calc.isPending, run: () => calc.mutate() }));
  }

  return (
    <div className="flex flex-col gap-2">
      <MetadataPanel sections={sections} />
      {calcError ? <ErrorState error={calcError} /> : null}
      {isFile && item ? <DependencyDeclaration packageType={packageType} path={path} /> : null}
    </div>
  );
}
