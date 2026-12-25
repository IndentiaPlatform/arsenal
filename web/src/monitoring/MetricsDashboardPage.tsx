/**
 * `/admin/monitoring/dashboard`: the headline metrics of this server at a
 * glance, and their last 24 hours.
 *
 * `GET /api/v1/admin/metrics/summary` feeds the page: rates over the last five
 * minutes, counts over the last hour, the current gauges, and one point per
 * minute of history. The backend keeps that history in memory, per server,
 * so it starts empty after a restart; long-term and fleet-wide views belong
 * in Prometheus and Grafana. Refreshes every 30 seconds.
 */
import { useQuery } from "@tanstack/react-query";
import { RefreshCw } from "lucide-react";
import { useMemo, type ReactElement } from "react";
import { Link } from "react-router";
import {
  Area,
  AreaChart,
  Bar,
  BarChart,
  CartesianGrid,
  Legend,
  Line,
  LineChart,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import { ChartPanel } from "@indentia/ui/ops/charts/chart-panel";
import { KpiStrip, type KpiStripMetric } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { monitoring, type CurrentMetrics } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import {
  chartRows,
  errorTone,
  formatBytes,
  formatCount,
  formatSeconds,
  formatShare,
  hasData,
  quotaPercent,
  windowLabel,
  type ChartRow,
} from "./metricsModel";

/** How often the page reads the metrics again. */
export const METRICS_REFRESH_MS = 30_000;

const TONE_CLASS = {
  success: "text-[var(--success)]",
  warning: "text-[var(--warning)]",
  critical: "text-[var(--danger)]",
  default: "",
} as const;

const COLORS = {
  primary: "var(--ar-blue)",
  danger: "var(--danger)",
  warning: "var(--warning)",
  success: "var(--ar-green)",
  violet: "var(--iu-violet)",
};

const AXIS = { fontSize: 11, fill: "var(--muted-foreground)" };
const TOOLTIP = {
  contentStyle: { background: "var(--card)", border: "1px solid var(--border)", borderRadius: 6, fontSize: 12 },
  labelStyle: { color: "var(--foreground)" },
};

function Chart({ title, subtitle, empty, emptyMessage, children }: { title: string; subtitle?: string; empty: boolean; emptyMessage: string; children: ReactElement }) {
  return (
    <ChartPanel title={title} subtitle={subtitle} empty={empty} emptyMessage={emptyMessage} contentClassName="h-56">
      <ResponsiveContainer width="100%" height="100%" minWidth={0}>
        {children}
      </ResponsiveContainer>
    </ChartPanel>
  );
}

function kpis(c: CurrentMetrics, t: ReturnType<typeof useI18n>["t"], locale: string) {
  const n = (v: number | null | undefined) => formatCount(v, locale);
  const rateWindow = c.rate_window_seconds ? t("metrics.window", { window: windowLabel(c.rate_window_seconds) }) : t("metrics.window.none");
  const countWindow = c.count_window_seconds ? t("metrics.window", { window: windowLabel(c.count_window_seconds) }) : t("metrics.window.none");
  const tone = errorTone(c.error_rate);
  const quota = quotaPercent(c);
  const traffic: KpiStripMetric[] = [
    { id: "rpm", label: t("metrics.kpi.requests"), value: n(c.requests_per_minute), subtitle: rateWindow },
    {
      id: "errors",
      label: t("metrics.kpi.errorRate"),
      value: <span className={TONE_CLASS[tone]}>{formatShare(c.error_rate)}</span>,
      subtitle: rateWindow,
    },
    { id: "p95", label: t("metrics.kpi.p95"), value: formatSeconds(c.p95_latency_seconds), subtitle: rateWindow },
    { id: "connections", label: t("metrics.kpi.connections"), value: n(c.http_connections_open), subtitle: t("metrics.now") },
  ];
  const activity: KpiStripMetric[] = [
    { id: "downloads", label: t("metrics.kpi.downloads"), value: n(c.downloads), subtitle: countWindow },
    { id: "uploads", label: t("metrics.kpi.uploads"), value: n(c.uploads), subtitle: countWindow },
    {
      id: "auth",
      label: t("metrics.kpi.authFailures"),
      value: <span className={c.auth_failures > 0 ? TONE_CLASS.warning : ""}>{n(c.auth_failures)}</span>,
      subtitle: countWindow,
    },
    {
      id: "scans",
      label: t("metrics.kpi.scans"),
      value: n(c.scans),
      subtitle: c.scan_failures > 0 ? t("metrics.scanFailures", { count: n(c.scan_failures) }) : countWindow,
    },
  ];
  const capacity: KpiStripMetric[] = [
    {
      id: "storage",
      label: t("metrics.kpi.storage"),
      value: formatBytes(c.storage_used_bytes),
      subtitle:
        quota === undefined
          ? t("metrics.noQuota")
          : t("metrics.ofQuota", { percent: `${Math.round(quota)}%`, quota: formatBytes(c.storage_quota_bytes) }),
    },
    { id: "artifacts", label: t("metrics.kpi.artifacts"), value: n(c.artifacts), subtitle: t("metrics.repositories", { count: n(c.repositories) }) },
    { id: "users", label: t("metrics.kpi.users"), value: n(c.users) },
    {
      id: "db",
      label: t("metrics.kpi.db"),
      value: c.db_connections_active === null ? "—" : `${n(c.db_connections_active)} / ${n(c.db_connections_max)}`,
      subtitle: t("metrics.db.hint"),
    },
    {
      id: "queue",
      label: t("metrics.kpi.scanQueue"),
      value: n(c.scan_queue_pending ?? 0),
      subtitle:
        c.scan_workers_capacity === null
          ? t("metrics.queue.pending")
          : t("metrics.workers", { busy: n(c.scan_workers_busy ?? 0), capacity: n(c.scan_workers_capacity) }),
    },
  ];
  return { traffic, activity, capacity };
}

function Charts({ rows }: { rows: ChartRow[] }) {
  const { t } = useI18n();
  const empty = t("metrics.chart.empty");
  return (
    <div className="grid gap-4 lg:grid-cols-2">
      <Chart title={t("metrics.chart.traffic")} subtitle={t("metrics.chart.traffic.sub")} empty={!hasData(rows, "requests")} emptyMessage={empty}>
        <AreaChart data={rows} margin={{ top: 8, right: 8, left: 0, bottom: 0 }}>
          <CartesianGrid strokeDasharray="3 3" stroke="var(--border)" vertical={false} />
          <XAxis dataKey="time" tick={AXIS} minTickGap={32} />
          <YAxis tick={AXIS} width={44} allowDecimals={false} />
          <Tooltip {...TOOLTIP} formatter={(v) => Math.round(Number(v) * 10) / 10} />
          <Legend wrapperStyle={{ fontSize: 12 }} />
          <Area type="monotone" dataKey="requests" name={t("metrics.series.requests")} stroke={COLORS.primary} fill={COLORS.primary} fillOpacity={0.15} isAnimationActive={false} />
          <Area type="monotone" dataKey="errors4xx" name={t("metrics.series.errors4xx")} stroke={COLORS.warning} fill={COLORS.warning} fillOpacity={0.15} isAnimationActive={false} />
          <Area type="monotone" dataKey="errors5xx" name={t("metrics.series.errors5xx")} stroke={COLORS.danger} fill={COLORS.danger} fillOpacity={0.2} isAnimationActive={false} />
        </AreaChart>
      </Chart>
      <Chart title={t("metrics.chart.latency")} subtitle={t("metrics.chart.latency.sub")} empty={!hasData(rows, "p95Ms")} emptyMessage={empty}>
        <LineChart data={rows} margin={{ top: 8, right: 8, left: 0, bottom: 0 }}>
          <CartesianGrid strokeDasharray="3 3" stroke="var(--border)" vertical={false} />
          <XAxis dataKey="time" tick={AXIS} minTickGap={32} />
          <YAxis tick={AXIS} width={44} unit=" ms" />
          <Tooltip {...TOOLTIP} formatter={(v) => `${v} ms`} />
          <Line type="monotone" dataKey="p95Ms" name="p95" stroke={COLORS.violet} dot={false} connectNulls isAnimationActive={false} />
        </LineChart>
      </Chart>
      <Chart title={t("metrics.chart.transfers")} subtitle={t("metrics.chart.transfers.sub")} empty={!hasData(rows, "downloads", "uploads")} emptyMessage={empty}>
        <BarChart data={rows} margin={{ top: 8, right: 8, left: 0, bottom: 0 }}>
          <CartesianGrid strokeDasharray="3 3" stroke="var(--border)" vertical={false} />
          <XAxis dataKey="time" tick={AXIS} minTickGap={32} />
          <YAxis tick={AXIS} width={44} allowDecimals={false} />
          <Tooltip {...TOOLTIP} />
          <Legend wrapperStyle={{ fontSize: 12 }} />
          <Bar dataKey="downloads" name={t("metrics.series.downloads")} fill={COLORS.primary} isAnimationActive={false} />
          <Bar dataKey="uploads" name={t("metrics.series.uploads")} fill={COLORS.success} isAnimationActive={false} />
        </BarChart>
      </Chart>
      <Chart title={t("metrics.chart.storage")} subtitle={t("metrics.chart.storage.sub")} empty={!hasData(rows, "storageBytes")} emptyMessage={empty}>
        <AreaChart data={rows} margin={{ top: 8, right: 8, left: 0, bottom: 0 }}>
          <CartesianGrid strokeDasharray="3 3" stroke="var(--border)" vertical={false} />
          <XAxis dataKey="time" tick={AXIS} minTickGap={32} />
          <YAxis tick={AXIS} width={64} tickFormatter={(v) => formatBytes(Number(v))} />
          <Tooltip {...TOOLTIP} formatter={(v) => formatBytes(Number(v))} />
          <Area type="stepAfter" dataKey="storageBytes" name={t("metrics.series.storage")} stroke={COLORS.success} fill={COLORS.success} fillOpacity={0.15} connectNulls isAnimationActive={false} />
        </AreaChart>
      </Chart>
    </div>
  );
}

export function MetricsDashboardPage() {
  const { t, locale } = useI18n();
  const tag = locale === "nl" ? "nl-NL" : "en-GB";
  const summary = useQuery({
    queryKey: ["metrics", "summary"],
    queryFn: ({ signal }) => monitoring.metricsSummary(signal),
    refetchInterval: METRICS_REFRESH_MS,
    staleTime: 0,
    retry: false,
  });
  const rows = useMemo(() => chartRows(summary.data?.series ?? [], tag), [summary.data, tag]);

  let body;
  if (summary.isPending) body = <Loading />;
  else if (summary.isError) body = <ErrorState error={summary.error} onRetry={() => void summary.refetch()} />;
  else if (!summary.data.enabled)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("metrics.disabled")}</EmptyTitle>
          <EmptyDescription>{t("metrics.disabled.hint")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  else {
    const k = kpis(summary.data.current, t, tag);
    body = (
      <>
        <div role="group" aria-label={t("metrics.group.traffic")}>
          <KpiStrip className="rounded-md border" metrics={k.traffic} />
        </div>
        <div role="group" aria-label={t("metrics.group.activity")}>
          <KpiStrip className="rounded-md border" metrics={k.activity} />
        </div>
        <div role="group" aria-label={t("metrics.group.capacity")}>
          <KpiStrip className="rounded-md border" metrics={k.capacity} />
        </div>
        <Charts rows={rows} />
        <p className="text-xs text-muted-foreground">
          {t("metrics.historyNote")}{" "}
          <Link className="underline" to="/docs/administration/monitoring-and-audit">
            {t("metrics.historyNote.link")}
          </Link>
        </p>
      </>
    );
  }

  const updated = summary.dataUpdatedAt ? new Date(summary.dataUpdatedAt).toLocaleTimeString(tag) : undefined;

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("metrics.title")}
        description={t("metrics.description")}
        actions={
          <div className="flex items-center gap-3">
            {updated && (
              <span className="text-xs text-muted-foreground" aria-live="polite">
                {t("metrics.updated", { time: updated })}
              </span>
            )}
            <Button type="button" variant="outline" onClick={() => void summary.refetch()} disabled={summary.isFetching}>
              <RefreshCw aria-hidden="true" />
              {t("metrics.refresh")}
            </Button>
          </div>
        }
      />
      {body}
    </section>
  );
}
