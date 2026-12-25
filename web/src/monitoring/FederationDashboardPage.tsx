/**
 * `/admin/monitoring/federation` (task 3.6): the federated repositories of the
 * header project scope by state (KPI tiles that filter the table), a table
 * with status, lag, members and the priority flag (applied at once), the most
 * lagging mirrors, the unavailable mirrors and the per-deployment view.
 * Filters live in the URL (`q`, `status`).
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Flag, Plus, RefreshCw } from "lucide-react";
import { useState } from "react";
import { Link, useSearchParams } from "react-router";
import { ChartPanel } from "@indentia/ui/ops/charts/chart-panel";
import { DataTable, FilterBar } from "@indentia/ui/ops/data";
import { AlertBanner, KpiStrip, ProgressBar } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Toggle } from "@indentia/ui/primitives/toggle";
import { artifactory, queries, type FederationDeploymentState, type FederationPriority, type FederationRepoState } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { formatLag } from "../repositories/federationModel";
import { filterStates, isHighPriority, isStateFilter, lagShare, lagTone, nextPriority, sortStates, STATE_FILTERS } from "./federationMonitorModel";
import { MirrorStatus } from "./MirrorStatus";

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

export const connectionsUrl = (key: string, project: string | undefined) =>
  withScope(`/admin/monitoring/federation/${encodeURIComponent(key)}/connections`, project);

export function FederationDashboardPage() {
  const { t, locale } = useI18n();
  const client = useQueryClient();
  const [project] = useProjectScope();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const rawStatus = params.get("status");
  const status = isStateFilter(rawStatus) ? rawStatus : undefined;
  const summary = useQuery(queries.federationSummary(project));
  const states = useQuery(queries.federationStates(project));
  const [done, setDone] = useState("");

  const update = (next: Record<string, string | undefined>) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        for (const [k, v] of Object.entries(next)) {
          if (v) p.set(k, v);
          else p.delete(k);
        }
        return p;
      },
      { replace: true },
    );

  const priority = useMutation({
    mutationFn: ({ key, value }: { key: string; value: FederationPriority }) => artifactory.federationSetPriority(key, value),
    onMutate: ({ key, value }) => {
      setDone("");
      const queryKey = queries.federationStates(project).queryKey;
      const before = client.getQueryData(queryKey);
      client.setQueryData(queryKey, (rows) => rows?.map((r) => (r.repoKey === key ? { ...r, priority: value } : r)));
      return { before };
    },
    onError: (_e, _v, ctx) => client.setQueryData(queries.federationStates(project).queryKey, ctx?.before),
    onSuccess: (_r, { key, value }) =>
      setDone(t("fedmon.priority.done", { key, priority: t(value === "HIGH" ? "fedmon.priority.high" : "fedmon.priority.standard") })),
  });

  const refreshing = client.isFetching({ queryKey: queries.keys.federationMonitor }) > 0;
  const refresh = () => void client.invalidateQueries({ queryKey: queries.keys.federationMonitor });
  const n = (v: number | undefined) => (v ?? 0).toLocaleString(locale);

  const columns: ColumnDef<FederationRepoState, unknown>[] = [
    {
      id: "repo",
      accessorKey: "repoKey",
      header: t("fedmon.col.repo"),
      cell: ({ row }) => (
        <Link className="font-medium underline-offset-4 hover:underline" to={connectionsUrl(row.original.repoKey, project)}>
          {row.original.repoKey}
        </Link>
      ),
    },
    { id: "packageType", accessorFn: (r) => r.packageType ?? "", header: t("fedmon.col.packageType") },
    { id: "status", accessorKey: "status", header: t("fedmon.col.status"), cell: ({ row }) => <MirrorStatus status={row.original.status} /> },
    { id: "lag", accessorFn: (r) => r.lagMs ?? -1, header: t("fedmon.col.lag"), cell: ({ row }) => formatLag(row.original.lagMs, locale) },
    { id: "members", accessorFn: (r) => r.memberCount ?? 0, header: t("fedmon.col.members"), meta: { align: "right" } },
    {
      id: "last",
      accessorFn: (r) => r.lastEventTime ?? "",
      header: t("fedmon.col.lastEvent"),
      cell: ({ row }) => formatDate(row.original.lastEventTime, locale),
    },
    {
      id: "priority",
      accessorFn: (r) => (isHighPriority(r.priority) ? 1 : 0),
      header: t("fedmon.col.priority"),
      cell: ({ row }) => {
        const high = isHighPriority(row.original.priority);
        return (
          <Toggle
            size="sm"
            variant="outline"
            pressed={high}
            aria-label={t("fedmon.priority.toggle", { key: row.original.repoKey })}
            disabled={priority.isPending}
            onPressedChange={() => priority.mutate({ key: row.original.repoKey, value: nextPriority(row.original.priority) })}
          >
            <Flag aria-hidden="true" className={high ? "fill-current" : undefined} />
            {t(high ? "fedmon.priority.high" : "fedmon.priority.standard")}
          </Toggle>
        );
      },
    },
  ];

  let body;
  if (states.isPending) body = <Loading />;
  else if (states.isError) body = <ErrorState error={states.error} onRetry={() => void states.refetch()} />;
  else if (states.data.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("fedmon.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("fedmon.empty.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button asChild>
            <Link to={withScope("/admin/repositories/new/federated", project)}>
              <Plus aria-hidden="true" />
              {t("fedmon.empty.create")}
            </Link>
          </Button>
        </EmptyContent>
      </Empty>
    );
  else {
    const shown = sortStates(filterStates(states.data, q, status));
    body = (
      <>
        <FilterBar
          searchValue={q}
          onSearchChange={(s) => update({ q: s || undefined })}
          searchPlaceholder={t("fedmon.filter.key")}
          filters={[
            {
              id: "status",
              label: t("fedmon.filter.status"),
              value: status,
              options: STATE_FILTERS.map((s) => ({ value: s, label: t(`fedmon.summary.${s}`) })),
            },
          ]}
          onFilterChange={(id, value) => update({ [id]: value })}
          onClearAll={() => update({ q: undefined, status: undefined })}
          viewToggle={
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {t("fedmon.count", { shown: shown.length, total: states.data.length })}
            </span>
          }
        />
        <DataTable columns={columns} data={shown} getRowId={(r) => r.repoKey} emptyLabel={t("fedmon.noMatch")} />
      </>
    );
  }

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("fedmon.title")}
        description={t("fedmon.description")}
        actions={
          <Button variant="outline" onClick={refresh} disabled={refreshing}>
            <RefreshCw aria-hidden="true" className={refreshing ? "animate-spin" : undefined} />
            {refreshing ? t("fedmon.refreshing") : t("fedmon.refresh")}
          </Button>
        }
      />
      {served("GET /artifactory/api/federation/status/unavailableMirrors") && <UnavailableMirrors />}
      <section aria-label={t("fedmon.summary")}>
        {summary.isPending ? (
          <Loading />
        ) : summary.isError ? (
          <ErrorState error={summary.error} onRetry={() => void summary.refetch()} />
        ) : (
          <KpiStrip
            metrics={[
              { id: "healthy", label: t("fedmon.summary.healthy"), value: n(summary.data.inSync), subtitle: t("fedmon.summary.filter") },
              { id: "lagging", label: t("fedmon.summary.lagging"), value: n(summary.data.lagging), subtitle: t("fedmon.summary.filter") },
              { id: "failing", label: t("fedmon.summary.failing"), value: n(summary.data.failing), subtitle: t("fedmon.summary.filter") },
              { id: "paused", label: t("fedmon.summary.paused"), value: n(summary.data.paused), subtitle: t("fedmon.summary.filter") },
            ]}
            onMetricClick={(id) => update({ status: id === status ? undefined : id })}
          />
        )}
      </section>
      <section aria-labelledby="fedmon-repos" className="flex flex-col gap-3">
        <h2 id="fedmon-repos" className="text-lg font-semibold">
          {t("fedmon.repos")}
        </h2>
        <p role="status" className="text-sm text-muted-foreground empty:hidden">
          {priority.isPending ? t("fedmon.working") : done}
        </p>
        {priority.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{message(priority.error)}</AlertDescription>
          </Alert>
        ) : null}
        {body}
      </section>
      {served("GET /artifactory/api/federation/status/mirrorsLag") && <MirrorsLag />}
      {served("GET /artifactory/api/federation/state") && <Deployments />}
    </section>
  );
}

/** Banner over the page when mirrors cannot be reached; nothing when all are reachable. */
function UnavailableMirrors() {
  const { t, locale } = useI18n();
  const unavailable = useQuery(queries.federationUnavailable());
  if (unavailable.isError) return <ErrorState error={unavailable.error} onRetry={() => void unavailable.refetch()} />;
  const list = unavailable.data ?? [];
  if (list.length === 0) return null;
  return (
    <AlertBanner
        severity="critical"
        message={t("fedmon.unavailable", { count: list.length })}
        details={
          <ul className="flex flex-col gap-0.5">
            {list.map((m) => (
              <li key={`${m.repoKey} ${m.url}`}>
                <span className="break-all">{t("fedmon.unavailable.item", { repo: m.repoKey, url: m.url })}</span>
                {m.since ? <span> · {t("fedmon.unavailable.since", { date: formatDate(m.since, locale) })}</span> : null}
                {m.reason ? <span> · {m.reason}</span> : null}
              </li>
            ))}
          </ul>
        }
      />
  );
}

/** The most lagging mirrors as horizontal bars relative to the largest lag. */
function MirrorsLag() {
  const { t, locale } = useI18n();
  const lag = useQuery(queries.federationMirrorsLag());
  const rows = (lag.data ?? []).filter((m) => m.lagMs > 0);
  const max = Math.max(0, ...rows.map((m) => m.lagMs));
  return (
    <ChartPanel
        title={t("fedmon.lag.title")}
        subtitle={t("fedmon.lag.subtitle")}
        loading={lag.isPending}
        empty={lag.isSuccess && rows.length === 0}
        emptyMessage={t("fedmon.lag.empty")}
      >
        {lag.isError ? (
          <ErrorState error={lag.error} onRetry={() => void lag.refetch()} />
        ) : (
          <ul className="flex flex-col gap-3">
            {rows.map((m) => (
              <li key={`${m.repoKey} ${m.url}`}>
                <ProgressBar
                  value={lagShare(m.lagMs, max)}
                  tone={lagTone(m.lagMs)}
                  showPercent={false}
                  label={t("fedmon.lag.bar", { repo: m.repoKey, url: m.url, lag: formatLag(m.lagMs, locale) })}
                />
              </li>
            ))}
          </ul>
        )}
    </ChartPanel>
  );
}

/** Per remote deployment: binaries to fetch, fetch failures, state and the most delayed lag. */
function Deployments() {
  const { t, locale } = useI18n();
  const deployments = useQuery(queries.federationDeployments());
  const columns: ColumnDef<FederationDeploymentState, unknown>[] = [
    {
      id: "url",
      accessorKey: "url",
      header: t("fedmon.col.deployment"),
      cell: ({ row }) => <span className="font-mono text-xs break-all">{row.original.url}</span>,
    },
    { id: "status", accessorKey: "status", header: t("fedmon.col.status"), cell: ({ row }) => <MirrorStatus status={row.original.status} /> },
    { id: "toFetch", accessorFn: (r) => r.binariesToFetch ?? 0, header: t("fedmon.col.toFetch"), cell: ({ getValue }) => Number(getValue()).toLocaleString(locale), meta: { align: "right" } },
    { id: "fetchFailures", accessorFn: (r) => r.fetchFailures ?? 0, header: t("fedmon.col.fetchFailures"), meta: { align: "right" } },
    { id: "mostDelayed", accessorFn: (r) => r.mostDelayedLagMs ?? -1, header: t("fedmon.col.mostDelayed"), cell: ({ row }) => formatLag(row.original.mostDelayedLagMs, locale) },
  ];
  return (
    <section aria-labelledby="fedmon-deployments" className="flex flex-col gap-3">
      <div>
        <h2 id="fedmon-deployments" className="text-lg font-semibold">
          {t("fedmon.deployments")}
        </h2>
        <p className="text-sm text-muted-foreground">{t("fedmon.deployments.description")}</p>
      </div>
      {deployments.isPending ? (
        <Loading />
      ) : deployments.isError ? (
        <ErrorState error={deployments.error} onRetry={() => void deployments.refetch()} />
      ) : (
        <DataTable columns={columns} data={deployments.data} getRowId={(r) => r.url} emptyLabel={t("fedmon.deployments.empty")} density="compact" />
      )}
    </section>
  );
}
