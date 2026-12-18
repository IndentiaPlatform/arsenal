/**
 * `/admin/monitoring/services` (task 9.7): is the platform up and ready, and
 * the state of every service on every node with its URL, version, last
 * heartbeat, start time and details. Refreshes every 30 seconds.
 *
 * `GET /artifactory/api/system/ping` and `GET /artifactory/api/v1/system/readiness`
 * feed the tiles; `GET /router/api/v1/system/health` lists the services.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { RefreshCw } from "lucide-react";
import { useMemo } from "react";
import { DataTable, FilterBar } from "@indentia/ui/ops/data";
import { KpiStrip, StatusBadge, type StatusBadgeVariant } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { artifactory, monitoring } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { serviceRows, serviceSummary, type ServiceRow, type ServiceState } from "./monitoringModel";
import { useFilterParam } from "./useFilterParam";

/** How often the page reads the status again. */
export const SERVICE_REFRESH_MS = 30_000;

const PENDING = "…";

const BADGE: Record<ServiceState, { key: MessageKey; variant: StatusBadgeVariant }> = {
  healthy: { key: "services.state.healthy", variant: "success" },
  starting: { key: "services.state.starting", variant: "pending" },
  unhealthy: { key: "services.state.unhealthy", variant: "critical" },
  unknown: { key: "services.state.unknown", variant: "neutral" },
};

export function ServiceStateBadge({ state, raw }: { state: ServiceState; raw?: string }) {
  const { t } = useI18n();
  const b = BADGE[state];
  return (
    <StatusBadge variant={b.variant} textCase="normal" title={raw || undefined}>
      {t(b.key)}
    </StatusBadge>
  );
}

export function ServiceStatusPage() {
  const { t, locale } = useI18n();
  const [q, setQ] = useFilterParam();
  const every = { refetchInterval: SERVICE_REFRESH_MS, staleTime: 0, retry: false } as const;
  const ping = useQuery({ queryKey: ["system", "ping"], queryFn: () => artifactory.ping(), ...every });
  const ready = useQuery({ queryKey: ["system", "readiness"], queryFn: ({ signal }) => monitoring.readiness(signal), ...every });
  const health = useQuery({ queryKey: ["system", "health"], queryFn: ({ signal }) => monitoring.health(signal), ...every });

  const rows = useMemo(() => serviceRows(health.data), [health.data]);
  const sum = serviceSummary(rows);
  const needle = q.trim().toLowerCase();
  const shown = needle ? rows.filter((r) => `${r.name} ${r.node} ${r.url ?? ""}`.toLowerCase().includes(needle)) : rows;
  const fmt = (iso?: string) => formatDate(iso, locale === "nl" ? "nl-NL" : "en-GB");

  const columns = useMemo<ColumnDef<ServiceRow, unknown>[]>(
    () => [
      { id: "name", accessorKey: "name", header: t("services.col.service"), cell: ({ row }) => <span className="font-medium">{row.original.name}</span> },
      { id: "node", accessorKey: "node", header: t("services.col.node"), cell: ({ row }) => row.original.node || "—" },
      {
        id: "state",
        accessorFn: (r) => r.state,
        header: t("services.col.state"),
        cell: ({ row }) => <ServiceStateBadge state={row.original.state} raw={row.original.rawState} />,
      },
      { id: "url", accessorKey: "url", header: t("services.col.url"), cell: ({ row }) => (row.original.url ? <code className="text-xs break-all">{row.original.url}</code> : "—") },
      { id: "version", accessorKey: "version", header: t("services.col.version"), cell: ({ row }) => row.original.version ?? "—" },
      { id: "heartbeat", accessorKey: "heartbeat", header: t("services.col.heartbeat"), cell: ({ row }) => fmt(row.original.heartbeat) },
      { id: "started", accessorKey: "started", header: t("services.col.started"), cell: ({ row }) => fmt(row.original.started) },
      { id: "details", accessorKey: "details", header: t("services.col.details"), cell: ({ row }) => row.original.details ?? "—" },
    ],
    // eslint-disable-next-line react-hooks/exhaustive-deps -- fmt only depends on locale
    [t, locale],
  );

  const refresh = () => {
    void ping.refetch();
    void ready.refetch();
    void health.refetch();
  };

  let body;
  if (health.isPending) body = <Loading />;
  else if (health.isError) body = <ErrorState error={health.error} onRetry={() => void health.refetch()} />;
  else if (rows.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("services.empty")}</EmptyTitle>
          <EmptyDescription>{t("services.empty.hint")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  else
    body = (
      <>
        <FilterBar
          searchValue={q}
          onSearchChange={setQ}
          searchPlaceholder={t("services.filter")}
          viewToggle={
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {t("settings.count", { shown: shown.length, total: rows.length })}
            </span>
          }
        />
        <DataTable columns={columns} data={shown} getRowId={(r) => r.id} emptyLabel={t("settings.noMatch")} />
      </>
    );

  const updated = health.dataUpdatedAt ? new Date(health.dataUpdatedAt).toLocaleTimeString(locale === "nl" ? "nl-NL" : "en-GB") : undefined;

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("services.title")}
        description={t("services.description")}
        actions={
          <Button type="button" variant="outline" onClick={refresh} disabled={health.isFetching}>
            <RefreshCw aria-hidden="true" />
            {t("services.refresh")}
          </Button>
        }
      />
      <div role="group" aria-label={t("services.kpis")} aria-busy={ping.isPending || ready.isPending || health.isPending}>
        <KpiStrip
          className="rounded-md border"
          metrics={[
            { id: "platform", label: t("services.kpi.platform"), value: ping.isPending ? PENDING : ping.isSuccess ? t("overview.online") : t("overview.offline") },
            {
              id: "ready",
              label: t("services.kpi.readiness"),
              value: ready.isPending ? PENDING : ready.isSuccess && (ready.data?.code ?? "OK").toUpperCase() === "OK" ? t("services.ready") : t("services.notReady"),
            },
            {
              id: "healthy",
              label: t("services.kpi.healthy"),
              value: health.isSuccess ? t("services.kpi.healthyValue", { healthy: sum.healthy, total: sum.total }) : health.isPending ? PENDING : "—",
              subtitle: health.isSuccess && sum.problems > 0 ? t("services.kpi.problems", { n: sum.problems }) : undefined,
            },
            { id: "nodes", label: t("services.kpi.nodes"), value: health.isSuccess ? String(sum.nodes) : health.isPending ? PENDING : "—" },
          ]}
        />
      </div>
      {updated ? (
        <p role="status" className="-mt-3 text-sm text-muted-foreground">
          {t("services.updated", { time: updated, seconds: SERVICE_REFRESH_MS / 1000 })}
        </p>
      ) : null}
      {body}
    </section>
  );
}
