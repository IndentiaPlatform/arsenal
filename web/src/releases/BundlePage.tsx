/**
 * `/release-bundles/:name` (task 8.1): one release bundle with its latest
 * version and a **Versions** tab (lifecycle status, stage, tag and last
 * activity; search in `?q=`). A version opens its page (task 8.3, which
 * comes back here with a notice after Delete version). The **Stages board**
 * tab (`?tab=stages`, task 8.4) places the versions per lifecycle stage.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { ArrowLeft } from "lucide-react";
import { useMemo } from "react";
import { Link, useLocation, useNavigate, useParams, useSearchParams } from "react-router";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { DataTable, TagChip } from "@indentia/ui/ops/data";
import { PageHeading, SearchField } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { ApiError, queries } from "../api";
import type { ReleaseBundleRecord } from "../api/types";
import { useProjectScope, withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { None } from "../builds/BuildsPage";
import { bundlePath, byLastActivity, lastActivity, matchesVersion, statusVariant } from "./model";
import { bundleRecords, latestRecord } from "./queries";
import type { CreatedState } from "./CreateBundlePage";
import type { DeletedState } from "./VersionPage";
import { CreateBundleMenu, PartError, useStatusLabel } from "./ReleaseBundlesPage";
import { StagesBoard } from "./StagesBoard";

export function BundleRoute() {
  const { name = "" } = useParams();
  return <BundlePage key={name} name={name} />;
}

function BundlePage({ name }: { name: string }) {
  const { t, locale } = useI18n();
  const statusLabel = useStatusLabel();
  const navigate = useNavigate();
  const [project] = useProjectScope();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const nav = useLocation().state as (CreatedState & DeletedState) | null;
  const created = nav?.createdVersion;
  const deleted = nav?.deletedVersion;
  const tab = params.get("tab") === "stages" ? "stages" : "versions";
  const me = useQuery(queries.me());
  const records = useQuery(bundleRecords(name, project));
  const latest = useQuery(latestRecord(name, project));

  const versions = useMemo(() => [...(records.data?.versions ?? [])].sort(byLastActivity), [records.data]);
  const shown = versions.filter((v) => matchesVersion(v, q));
  const latestVersion = latest.data?.release_bundle_version;
  const open = (v: ReleaseBundleRecord) => navigate(withScope(bundlePath(name, v.release_bundle_version), project));

  const setTab = (value: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value === "stages") p.set("tab", value);
        else p.delete("tab");
        return p;
      },
      { replace: true },
    );

  const setQuery = (value: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set("q", value);
        else p.delete("q");
        return p;
      },
      { replace: true },
    );

  const back = (
    <Link to={withScope("/release-bundles", project)} className="inline-flex w-fit items-center gap-1 text-sm text-muted-foreground underline-offset-4 hover:underline">
      <ArrowLeft aria-hidden="true" className="size-4" />
      {t("bundles.back")}
    </Link>
  );

  if (records.isError && records.error instanceof ApiError && records.error.status === 404) {
    return (
      <section className="flex flex-col gap-4">
        {back}
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t("bundles.notFound", { name })}</EmptyTitle>
            <EmptyDescription>{t("bundles.notFound.hint")}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      </section>
    );
  }

  const columns: ColumnDef<ReleaseBundleRecord, unknown>[] = [
    {
      id: "version",
      accessorKey: "release_bundle_version",
      header: t("bundles.versions.col.version"),
      cell: ({ row }) => (
        <span className="flex items-center gap-2">
          <Link
            className="font-medium tabular-nums underline-offset-4 hover:underline"
            to={withScope(bundlePath(name, row.original.release_bundle_version), project)}
            onClick={(e) => e.stopPropagation()}
          >
            {row.original.release_bundle_version}
          </Link>
          {row.original.release_bundle_version === latestVersion ? <Badge variant="secondary">{t("bundles.latest")}</Badge> : null}
        </span>
      ),
    },
    {
      id: "status",
      accessorFn: (r) => r.status ?? "",
      header: t("bundles.versions.col.status"),
      cell: ({ row }) =>
        row.original.status ? (
          <StatusBadge variant={statusVariant(row.original.status)} textCase="normal">
            {statusLabel(row.original.status)}
          </StatusBadge>
        ) : (
          <None />
        ),
    },
    {
      id: "stage",
      accessorFn: (r) => r.current_stage ?? "",
      header: t("bundles.versions.col.stage"),
      cell: ({ row }) => (row.original.current_stage ? <Badge variant="outline">{row.original.current_stage}</Badge> : <span className="text-muted-foreground">{t("bundles.stage.none")}</span>),
    },
    {
      id: "tag",
      accessorFn: (r) => r.tag ?? "",
      header: t("bundles.versions.col.tag"),
      cell: ({ row }) => (row.original.tag ? <TagChip label={row.original.tag} /> : <None />),
    },
    {
      id: "createdBy",
      accessorFn: (r) => r.created_by ?? "",
      header: t("bundles.versions.col.createdBy"),
      cell: ({ row }) => row.original.created_by || <None />,
    },
    {
      id: "activity",
      accessorFn: (r) => Date.parse(lastActivity(r) ?? "") || 0,
      header: t("bundles.versions.col.activity"),
      cell: ({ row }) => <span className="whitespace-nowrap">{formatDate(lastActivity(row.original), locale)}</span>,
    },
  ];

  let body;
  if (records.isPending) body = <Loading />;
  else if (records.isError) body = <ErrorState error={records.error} onRetry={() => void records.refetch()} />;
  else if (versions.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("bundles.versions.empty")}</EmptyTitle>
          <EmptyDescription>{t("bundles.versions.empty.hint")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  } else if (shown.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("bundles.versions.noMatch")}</EmptyTitle>
          <EmptyDescription>{t("bundles.versions.noMatch.hint", { q: q.trim() })}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" size="sm" onClick={() => setQuery("")}>
            {t("bundles.versions.clear")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else {
    body = (
      <DataTable
        columns={columns}
        data={shown}
        getRowId={(r) => r.release_bundle_version}
        onRowOpen={(r) => open(r)}
        maxHeight="65vh"
        emptyLabel={t("bundles.versions.noMatch")}
      />
    );
  }

  let latestText;
  if (latest.isPending) latestText = t("bundles.loadingCell");
  else if (latest.isError) latestText = records.isError ? null : t("bundles.unavailable");
  else latestText = latestVersion;

  return (
    <section className="flex flex-col gap-4">
      {back}
      <PageHeading
        title={name}
        description={
          <span className="flex flex-wrap items-center gap-2">
            {project ? <Badge variant="secondary">{project}</Badge> : null}
            {records.isSuccess ? <span>{t("bundles.versions.count", { total: records.data.total })}</span> : null}
            {latestText ? (
              <span>
                {t("bundles.latest.label")} <span className="tabular-nums">{latestText}</span>
              </span>
            ) : null}
          </span>
        }
        actions={<CreateBundleMenu project={project} bundle={name} label={t("bundles.createVersion")} />}
      />
      {created ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t("bundles.created", { version: created })}
        </p>
      ) : null}
      {deleted ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t("bundles.deleted", { version: deleted })}
        </p>
      ) : null}
      {latest.isError && !records.isError && !(latest.error instanceof ApiError && latest.error.status === 404) ? (
        <PartError text={t("bundles.latest.error")} onRetry={() => void latest.refetch()} />
      ) : null}
      <Tabs value={tab} onValueChange={setTab}>
        <TabsList variant="line" aria-label={t("bundles.tabs")}>
          <TabsTrigger value="versions">{t("bundles.tab.versions")}</TabsTrigger>
          <TabsTrigger value="stages">{t("bundles.tab.stages")}</TabsTrigger>
        </TabsList>
        <TabsContent value="versions" className="flex flex-col gap-3 pt-4">
          <div className="flex flex-wrap items-end gap-3">
            <SearchField
              id="bundle-versions-q"
              label={t("bundles.versions.search")}
              placeholder={t("bundles.versions.search.placeholder")}
              value={q}
              onChange={(e) => setQuery(e.target.value)}
              className="min-w-64 flex-1"
            />
            {records.isSuccess ? (
              <span className="text-xs text-muted-foreground" aria-live="polite">
                {t("bundles.versions.shown", { shown: shown.length, total: versions.length })}
              </span>
            ) : null}
          </div>
          {body}
        </TabsContent>
        <TabsContent value="stages" className="pt-4">
          {tab !== "stages" ? null : records.isPending ? (
            <Loading />
          ) : records.isError ? (
            <ErrorState error={records.error} onRetry={() => void records.refetch()} />
          ) : (
            <StagesBoard name={name} project={project} versions={versions} isAdmin={!!me.data?.is_admin} />
          )}
        </TabsContent>
      </Tabs>
    </section>
  );
}
