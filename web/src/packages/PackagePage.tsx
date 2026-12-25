/**
 * `/packages/:type/:name`: the versions of one package, newest first. For
 * Maven-style packages the server's GAVC index adds the latest version and
 * marks integration (snapshot) versions.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import type { ReactNode } from "react";
import { Link, useParams } from "react-router";
import { formatBytes } from "@indentia/ui/file-browser";
import { DataTable, MetadataPanel } from "@indentia/ui/ops/data";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { versionUrl, type PackageSummary, type PackageVersion } from "./model";
import { formatDate, TypeIcon, useScopeRepos } from "./PackagesPage";
import * as pq from "./queries";

/** Loads the package the route names from the index; renders the page states around `children`. */
export function PackageFrame({ children }: { children: (pkg: PackageSummary, project?: string) => ReactNode }) {
  const { t } = useI18n();
  const { type = "", name = "" } = useParams();
  const scope = useScopeRepos();
  const project = scope.project;
  const emptyScope = scope.keys?.length === 0;
  const detail = useQuery({ ...pq.packageDetail(type, name, scope.keys), enabled: scope.ready && !emptyScope });
  const error = scope.error ?? (pq.isNotFound(detail.error) ? null : detail.error);
  if (error) return <ErrorState error={error} onRetry={() => (scope.error ? scope.retry() : void detail.refetch())} />;
  if (!emptyScope && (!scope.ready || detail.isPending)) return <Loading />;
  const pkg = detail.data;
  if (!pkg) {
    return (
      <section className="flex flex-col gap-4">
        <BackToPackages project={project} />
        <Alert variant="destructive" role="alert">
          <AlertDescription>{t("packages.notFound", { name, type })}</AlertDescription>
        </Alert>
      </section>
    );
  }
  return <>{children(pkg, project)}</>;
}

export function BackToPackages({ project }: { project?: string }) {
  const { t } = useI18n();
  return (
    <Link className="text-sm text-primary hover:underline" to={withScope("/packages", project)}>
      {t("packages.back")}
    </Link>
  );
}

export function PackagePage() {
  return <PackageFrame>{(pkg, project) => <PackageVersions pkg={pkg} project={project} />}</PackageFrame>;
}

function PackageVersions({ pkg, project }: { pkg: PackageSummary; project?: string }) {
  const { t, locale } = useI18n();
  const maven = useQuery(pq.mavenVersions(pkg.type, pkg.name, pkg.repos));
  const integration = new Set(maven.data?.versions.filter((v) => v.integration).map((v) => v.version) ?? []);
  const latest = maven.data?.latest ?? pkg.latest;

  const columns: ColumnDef<PackageVersion, unknown>[] = [
    {
      id: "version",
      accessorKey: "version",
      header: t("packages.col.version"),
      cell: ({ row }) => {
        const v = row.original;
        return (
          <span className="flex items-center gap-2">
            <Link className="font-mono text-xs text-primary hover:underline" to={withScope(versionUrl(pkg.type, pkg.name, v.version), project)}>
              {v.version}
            </Link>
            {v.version === latest ? <Badge>{t("packages.latest")}</Badge> : null}
            {integration.has(v.version) ? <Badge variant="outline">{t("packages.integration")}</Badge> : null}
            {v.skill ? <Badge variant="secondary">{t("packages.skill")}</Badge> : null}
          </span>
        );
      },
    },
    { id: "repos", accessorFn: (v) => v.repos.join(", "), header: t("packages.col.repos") },
    { id: "files", accessorFn: (v) => v.files.length, header: t("packages.col.files") },
    { id: "size", accessorKey: "size", header: t("packages.col.size"), cell: ({ row }) => formatBytes(row.original.size) },
    { id: "modified", accessorFn: (v) => v.modified ?? "", header: t("packages.col.modified"), cell: ({ row }) => formatDate(row.original.modified, locale) },
  ];

  return (
    <section className="flex flex-col gap-4">
      <BackToPackages project={project} />
      <PageHeading title={pkg.name} description={pkg.typeLabel} icon={<TypeIcon type={pkg.type} className="size-5" />} />
      <div className="grid gap-4 lg:grid-cols-[1fr_18rem]">
        <section aria-label={t("packages.versions")}>
          <DataTable columns={columns} data={pkg.versions} getRowId={(v) => v.version} emptyLabel={t("packages.versions.empty")} />
        </section>
        <MetadataPanel
          sections={[
            {
              id: "summary",
              title: t("packages.summary"),
              fields: [
                { label: t("packages.col.type"), value: pkg.typeLabel },
                { label: t("packages.col.latest"), value: latest },
                { label: t("packages.col.versions"), value: String(pkg.versions.length) },
                { label: t("packages.col.repos"), value: pkg.repos.join(", ") },
                { label: t("packages.col.modified"), value: formatDate(pkg.modified, locale) },
              ],
            },
          ]}
        />
      </div>
    </section>
  );
}
