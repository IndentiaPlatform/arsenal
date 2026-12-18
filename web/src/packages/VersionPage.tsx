/**
 * `/packages/:type/:name/:version?tab=`: one package version. Overview
 * (summary, SKILL.md metadata, readme, files), Repositories (where it is
 * stored), Builds (the build runs that published it, with their CI run) and
 * Evidence (filtered by repository, task 8.7).
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { useState, type ReactNode } from "react";
import { Link, useParams, useSearchParams } from "react-router";
import { formatBytes } from "@indentia/ui/file-browser";
import { DataTable, MetadataPanel, type MetadataSection } from "@indentia/ui/ops/data";
import { DocumentPreview } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { queries } from "../api";
import { withScope } from "../app/scope";
import { artifactsUrl } from "../artifacts/paths";
import { ErrorState, Loading } from "../components/State";
import { EVIDENCE_PARAM, EvidenceTab } from "../evidence/EvidenceTab";
import { searchEvidence } from "../evidence/queries";
import { useI18n } from "../i18n/i18n";
import {
  commonFolder,
  packageUrl,
  parseSkill,
  readmeFile,
  skillFile,
  versionBuilds,
  type PackageFile,
  type PackageSummary,
  type PackageVersion,
} from "./model";
import { BackToPackages, PackageFrame } from "./PackagePage";
import { formatDate, TypeIcon } from "./PackagesPage";
import * as pq from "./queries";

const TABS = ["overview", "repositories", "builds", "evidence"] as const;
type Tab = (typeof TABS)[number];

export function VersionPage() {
  const { t } = useI18n();
  const { version = "" } = useParams();
  return (
    <PackageFrame>
      {(pkg, project) => {
        const v = pkg.versions.find((x) => x.version === version);
        if (!v) {
          return (
            <section className="flex flex-col gap-4">
              <Link className="text-sm text-primary hover:underline" to={withScope(packageUrl(pkg.type, pkg.name), project)}>
                {t("packages.backTo", { name: pkg.name })}
              </Link>
              <Alert variant="destructive" role="alert">
                <AlertDescription>{t("packages.version.notFound", { name: pkg.name, version })}</AlertDescription>
              </Alert>
            </section>
          );
        }
        return <VersionView pkg={pkg} v={v} project={project} />;
      }}
    </PackageFrame>
  );
}

function VersionView({ pkg, v, project }: { pkg: PackageSummary; v: PackageVersion; project?: string }) {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const raw = params.get("tab");
  const tab: Tab = (TABS as readonly string[]).includes(raw ?? "") ? (raw as Tab) : "overview";
  const setTab = (next: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (next === "overview") p.delete("tab");
        else p.set("tab", next);
        if (next !== "evidence") p.delete(EVIDENCE_PARAM);
        return p;
      },
      { replace: true },
    );

  return (
    <section className="flex flex-col gap-4">
      <nav aria-label={t("nav.breadcrumbs")} className="flex gap-1 text-sm">
        <BackToPackages project={project} />
        <span aria-hidden>/</span>
        <Link className="text-primary hover:underline" to={withScope(packageUrl(pkg.type, pkg.name), project)}>
          {pkg.name}
        </Link>
      </nav>
      <PageHeading
        title={`${pkg.name} ${v.version}`}
        description={pkg.typeLabel}
        icon={<TypeIcon type={pkg.type} className="size-5" />}
        actions={v.skill ? <Badge variant="secondary">{t("packages.skill")}</Badge> : undefined}
      />
      <Tabs value={tab} onValueChange={setTab}>
        <TabsList variant="line" aria-label={t("packages.version.tabs")}>
          <TabsTrigger value="overview">{t("packages.tab.overview")}</TabsTrigger>
          <TabsTrigger value="repositories">{t("packages.tab.repositories")}</TabsTrigger>
          <TabsTrigger value="builds">{t("packages.tab.builds")}</TabsTrigger>
          <TabsTrigger value="evidence">{t("evidence.tab")}</TabsTrigger>
        </TabsList>
        <TabsContent value="overview" className="pt-4">
          <Overview pkg={pkg} v={v} project={project} />
        </TabsContent>
        <TabsContent value="repositories" className="pt-4">
          <Repositories v={v} project={project} />
        </TabsContent>
        <TabsContent value="builds" className="pt-4">
          <Builds v={v} project={project} />
        </TabsContent>
        <TabsContent value="evidence" className="pt-4">
          {tab === "evidence" ? <PackageEvidence pkg={pkg} v={v} /> : null}
        </TabsContent>
      </Tabs>
    </section>
  );
}

function FileLink({ f, project, label }: { f: PackageFile; project?: string; label?: string }) {
  return (
    <Link className="text-primary hover:underline" to={withScope(artifactsUrl(f.repo, f.path, false), project)}>
      {label ?? f.name}
    </Link>
  );
}

function Overview({ pkg, v, project }: { pkg: PackageSummary; v: PackageVersion; project?: string }) {
  const { t, locale } = useI18n();
  const skill = skillFile(v.files);
  const readme = readmeFile(v.files);
  const skillText = useQuery({ ...pq.fileText(skill?.repo ?? "", skill?.path ?? ""), enabled: Boolean(skill) });
  const readmeText = useQuery({ ...pq.fileText(readme?.repo ?? "", readme?.path ?? ""), enabled: Boolean(readme) });

  const sections: MetadataSection[] = [
    {
      id: "summary",
      title: t("packages.summary"),
      fields: [
        { label: t("packages.col.name"), value: pkg.name, copyable: true },
        { label: t("packages.col.version"), value: v.version, copyable: true },
        { label: t("packages.col.type"), value: pkg.typeLabel },
        { label: t("packages.col.files"), value: String(v.files.length) },
        { label: t("packages.col.size"), value: formatBytes(v.size) },
        { label: t("packages.col.modified"), value: formatDate(v.modified, locale) },
      ],
    },
  ];
  if (skill) {
    const meta = skillText.data !== undefined ? parseSkill(skillText.data) : undefined;
    sections.push({
      id: "skill",
      title: t("packages.skill.metadata"),
      fields: meta?.fields.map((f) => ({ label: f.key, value: f.value })),
      emptyState: skillText.isPending ? t("common.loading") : skillText.isError ? t("packages.skill.error") : t("packages.skill.none"),
    });
  }

  const columns: ColumnDef<PackageFile, unknown>[] = [
    { id: "name", accessorKey: "name", header: t("packages.col.file"), cell: ({ row }) => <FileLink f={row.original} project={project} /> },
    { id: "repo", accessorKey: "repo", header: t("packages.col.repo") },
    { id: "size", accessorKey: "size", header: t("packages.col.size"), cell: ({ row }) => formatBytes(row.original.size) },
    { id: "modified", accessorFn: (f) => f.modified ?? "", header: t("packages.col.modified"), cell: ({ row }) => formatDate(row.original.modified, locale) },
  ];

  return (
    <div className="grid gap-4 lg:grid-cols-[1fr_20rem]">
      <div className="flex min-w-0 flex-col gap-4">
        <section aria-label={t("packages.readme")}>
          {!readme ? (
            <p className="rounded-md border p-4 text-sm text-muted-foreground">{t("packages.readme.none")}</p>
          ) : readmeText.isPending ? (
            <Loading />
          ) : readmeText.isError ? (
            <ErrorState error={readmeText.error} onRetry={() => readmeText.refetch()} />
          ) : (
            <Readme
              title={readme.name}
              text={readme === skill ? parseSkill(readmeText.data).body : readmeText.data}
              download={<FileLink f={readme} project={project} label={t("packages.readme.open")} />}
            />
          )}
        </section>
        <section aria-label={t("packages.files")}>
          <DataTable columns={columns} data={v.files} getRowId={(f) => `${f.repo}/${f.path}`} emptyLabel={t("packages.files.empty")} />
        </section>
      </div>
      <MetadataPanel sections={sections} />
    </div>
  );
}

const ZOOM_STEP = 10;

/** Readme text in the library document frame; zoom changes the text size. */
function Readme({ title, text, download }: { title: string; text: string; download: ReactNode }) {
  const [zoom, setZoom] = useState(100);
  return (
    <DocumentPreview
      title={title}
      zoom={zoom}
      onZoomIn={() => setZoom((z) => Math.min(200, z + ZOOM_STEP))}
      onZoomOut={() => setZoom((z) => Math.max(50, z - ZOOM_STEP))}
      onFit={() => setZoom(100)}
      downloadSlot={<span className="text-xs">{download}</span>}
      className="max-h-[32rem]"
    >
      <pre className="w-full self-start whitespace-pre-wrap break-words font-sans" style={{ fontSize: `${(0.875 * zoom) / 100}rem` }}>
        {text.trim()}
      </pre>
    </DocumentPreview>
  );
}

type RepoRow = { repo: string; folder: string; files: number; size: number };

function Repositories({ v, project }: { v: PackageVersion; project?: string }) {
  const { t } = useI18n();
  const rows: RepoRow[] = v.repos.map((repo) => {
    const files = v.files.filter((f) => f.repo === repo);
    return { repo, folder: commonFolder(files.map((f) => f.path)), files: files.length, size: files.reduce((n, f) => n + f.size, 0) };
  });
  const columns: ColumnDef<RepoRow, unknown>[] = [
    {
      id: "repo",
      accessorKey: "repo",
      header: t("packages.col.repo"),
      cell: ({ row }) => (
        <Link className="text-primary hover:underline" to={withScope(artifactsUrl(row.original.repo, row.original.folder, true), project)}>
          {row.original.repo}
        </Link>
      ),
    },
    { id: "folder", accessorKey: "folder", header: t("packages.col.location"), cell: ({ row }) => <span className="font-mono text-xs">{row.original.folder || "/"}</span> },
    { id: "files", accessorKey: "files", header: t("packages.col.files") },
    { id: "size", accessorKey: "size", header: t("packages.col.size"), cell: ({ row }) => formatBytes(row.original.size) },
  ];
  return (
    <section aria-label={t("packages.tab.repositories")}>
      <DataTable columns={columns} data={rows} getRowId={(r) => r.repo} emptyLabel={t("packages.files.empty")} />
    </section>
  );
}

function Builds({ v, project }: { v: PackageVersion; project?: string }) {
  const { t, locale } = useI18n();
  const runs = versionBuilds(v.files);
  const confirmed = useQuery(pq.confirmBuilds(runs, v.files));

  const columns: ColumnDef<pq.ConfirmedBuild, unknown>[] = [
    {
      id: "name",
      accessorKey: "name",
      header: t("packages.builds.build"),
      cell: ({ row }) => (
        <Link
          className="text-primary hover:underline"
          to={withScope(`/builds/${encodeURIComponent(row.original.name)}/${encodeURIComponent(row.original.number)}`, project)}
        >
          {row.original.name} #{row.original.number}
        </Link>
      ),
    },
    { id: "started", accessorFn: (b) => b.started ?? "", header: t("packages.builds.started"), cell: ({ row }) => formatDate(row.original.started, locale) },
    {
      id: "files",
      accessorKey: "confirmed",
      header: t("packages.builds.files"),
      cell: ({ row }) => t("packages.builds.filesOf", { count: row.original.confirmed, total: v.files.length }),
    },
    {
      id: "ci",
      accessorFn: (b) => b.ciUrl ?? "",
      header: t("packages.builds.ci"),
      cell: ({ row }) =>
        row.original.ciUrl ? (
          <a className="text-primary hover:underline" href={row.original.ciUrl} target="_blank" rel="noopener noreferrer">
            {t("packages.builds.ciOpen", { name: row.original.name, number: row.original.number })}
          </a>
        ) : (
          <span className="text-muted-foreground">{t("packages.builds.ciNone")}</span>
        ),
    },
  ];

  return (
    <section aria-label={t("packages.tab.builds")} className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("packages.builds.hint")}</p>
      {runs.length === 0 ? (
        <p className="rounded-md border p-4 text-sm text-muted-foreground">{t("packages.builds.empty")}</p>
      ) : confirmed.isPending ? (
        <Loading />
      ) : confirmed.isError ? (
        <ErrorState error={confirmed.error} onRetry={() => confirmed.refetch()} />
      ) : (
        <DataTable columns={columns} data={confirmed.data} getRowId={(b) => `${b.name}#${b.number}`} emptyLabel={t("packages.builds.empty")} />
      )}
    </section>
  );
}

/** Evidence of the package version, optionally of one repository it is stored in. */
function PackageEvidence({ pkg, v }: { pkg: PackageSummary; v: PackageVersion }) {
  const { t } = useI18n();
  const me = useQuery(queries.me());
  const [repo, setRepo] = useState("");
  const repos = [...new Set(v.files.map((f) => f.repo))].sort();
  const query = { package_type: pkg.type, package_name: pkg.name, package_version: v.version, repository_key: repo || undefined };
  return (
    <EvidenceTab
      label={t("evidence.tab")}
      isAdmin={!!me.data?.is_admin}
      emptyHint={t("evidence.hint.package")}
      sources={[{ query: searchEvidence(query), subject: repo || `${pkg.name} ${v.version}` }]}
      toolbar={
        <div className="flex flex-col gap-1.5 self-start">
          <Label htmlFor="evidence-repo">{t("evidence.repo.label")}</Label>
          <NativeSelect id="evidence-repo" value={repo} onChange={(e) => setRepo(e.target.value)}>
            <NativeSelectOption value="">{t("evidence.repo.all")}</NativeSelectOption>
            {repos.map((r) => (
              <NativeSelectOption key={r} value={r}>
                {r}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </div>
      }
    />
  );
}
