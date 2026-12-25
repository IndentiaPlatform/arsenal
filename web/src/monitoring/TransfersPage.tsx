/**
 * `/admin/monitoring/transfers`: how transfers between this instance and its
 * peers are going.
 *
 * `GET /api/v1/peers/transfers` is read every two seconds: the server keeps
 * running transfers and the last 15 minutes in memory, per process, so both
 * start empty after a restart. `GET /api/v1/peers/transfers/tasks` counts the
 * queue in the database and is read every 15 seconds.
 */
import { PeerSettings, RetryTransfer } from "./PeerSettings";
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { ArrowDown, ArrowUp } from "lucide-react";
import { useMemo, useState, type ReactNode } from "react";
import { Area, AreaChart, CartesianGrid, Legend, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import { ChartPanel } from "@indentia/ui/ops/charts/chart-panel";
import { DataTable } from "@indentia/ui/ops/data";
import { KpiStrip, ProgressBar, StatusBadge, type KpiStripMetric } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Card } from "@indentia/ui/primitives/card";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { transfers, type LiveTransfer, type TransferTask, type TransferTaskState } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { formatBytes, formatCount } from "./metricsModel";
import { RECEIVE_COLOR, SEND_COLOR, TransferMap } from "./TransferMap";
import {
  formatDuration,
  itemName,
  percentDone,
  secondsLeft,
  speedRows,
  totalCounts,
  totalSpeed,
  transferNodes,
  type SpeedRow,
} from "./transfersModel";

/** How often the running transfers are read. */
export const LIVE_REFRESH_MS = 2_000;
/** How often the queue is counted. */
export const TASKS_REFRESH_MS = 15_000;

const AXIS = { fontSize: 11, fill: "var(--muted-foreground)" };
const TOOLTIP = {
  contentStyle: { background: "var(--card)", border: "1px solid var(--border)", borderRadius: 6, fontSize: 12 },
  labelStyle: { color: "var(--foreground)" },
  itemStyle: { color: "var(--foreground)" },
};
const STATES: TransferTaskState[] = ["waiting", "failed", "completed"];
const perSecond = (n: number) => `${formatBytes(n)}/s`;

function Section({ id, title, children }: { id: string; title: string; children: ReactNode }) {
  return (
    <section aria-labelledby={id} className="flex min-w-0 flex-col gap-3">
      <h2 id={id} className="text-lg font-semibold">
        {title}
      </h2>
      {children}
    </section>
  );
}

function LiveRow({ transfer: x, to }: { transfer: LiveTransfer; to: "peer" | "here" }) {
  const { t } = useI18n();
  const sending = to === "peer";
  const Arrow = sending ? ArrowUp : ArrowDown;
  const percent = percentDone(x);
  const left = secondsLeft(x);
  const other = x.peer_name ?? t(sending ? "transfers.unknownPeer" : "transfers.unknownSender");
  const label = x.layer && x.layers ? t("transfers.layer", { layer: x.layer, layers: x.layers }) : x.digest ? t("transfers.oneLayer") : t("transfers.file");
  const facts = [
    x.size_bytes === null ? formatBytes(x.done_bytes) : t("transfers.doneOf", { done: formatBytes(x.done_bytes), size: formatBytes(x.size_bytes) }),
    x.state === "active" ? perSecond(x.bytes_per_second) : undefined,
    left === undefined ? undefined : t("transfers.left", { time: formatDuration(left) }),
    x.resumed_from_bytes === null ? undefined : t("transfers.resumed", { bytes: formatBytes(x.resumed_from_bytes) }),
  ].filter(Boolean);
  return (
    <li className="flex min-w-0 flex-col gap-2 p-4">
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <Arrow aria-hidden="true" className="size-4 shrink-0" style={{ color: sending ? SEND_COLOR : RECEIVE_COLOR }} />
        <span className="min-w-0 font-mono text-xs font-medium break-all">{x.name}</span>
        {x.repository ? <Badge variant="secondary">{x.repository}</Badge> : null}
        <span className="text-xs text-muted-foreground">{t(sending ? "transfers.to" : "transfers.from", { name: other })}</span>
        {x.state === "interrupted" ? (
          <StatusBadge variant="warning" textCase="normal">
            {t("transfers.state.interrupted")}
          </StatusBadge>
        ) : x.state === "finishing" ? (
          <StatusBadge variant="info" textCase="normal">
            {t("transfers.state.finishing")}
          </StatusBadge>
        ) : null}
      </div>
      {percent === undefined ? null : <ProgressBar label={label} value={percent} tone={x.state === "interrupted" ? "warning" : "default"} />}
      <p className="flex flex-wrap gap-x-3 text-xs text-muted-foreground tabular-nums">
        {facts.map((fact) => (
          <span key={fact}>{fact}</span>
        ))}
      </p>
    </li>
  );
}

function SpeedChart({ rows }: { rows: SpeedRow[] }) {
  const { t } = useI18n();
  return (
    <ChartPanel
      title={t("transfers.chart")}
      subtitle={t("transfers.chart.sub")}
      empty={!rows.some((r) => r.sent > 0 || r.received > 0)}
      emptyMessage={t("transfers.chart.empty")}
      contentClassName="h-56"
    >
      <ResponsiveContainer width="100%" height="100%" minWidth={0}>
        <AreaChart data={rows} margin={{ top: 8, right: 8, left: 0, bottom: 0 }}>
          <CartesianGrid strokeDasharray="3 3" stroke="var(--border)" vertical={false} />
          <XAxis dataKey="time" tick={AXIS} minTickGap={48} />
          <YAxis tick={AXIS} width={76} tickFormatter={(v) => perSecond(Number(v))} />
          <Tooltip {...TOOLTIP} formatter={(v) => perSecond(Number(v))} />
          <Legend itemSorter={null} wrapperStyle={{ fontSize: 12 }} formatter={(name) => <span className="text-foreground">{name}</span>} />
          <Area type="stepBefore" dataKey="sent" name={t("transfers.sending")} stroke={SEND_COLOR} strokeWidth={2} fill={SEND_COLOR} fillOpacity={0.12} isAnimationActive={false} />
          <Area type="stepBefore" dataKey="received" name={t("transfers.receiving")} stroke={RECEIVE_COLOR} strokeWidth={2} strokeDasharray="5 3" fill={RECEIVE_COLOR} fillOpacity={0.12} isAnimationActive={false} />
        </AreaChart>
      </ResponsiveContainer>
    </ChartPanel>
  );
}

function useColumns(state: TransferTaskState): ColumnDef<TransferTask, unknown>[] {
  const { t, locale } = useI18n();
  const date = (iso: string | null) => <span className="whitespace-nowrap">{formatDate(iso ?? undefined, locale)}</span>;
  const item: ColumnDef<TransferTask, unknown> = {
    id: "item",
    accessorFn: (r) => itemName(r.path),
    header: t("transfers.col.item"),
    cell: ({ row, getValue }) => (
      <span className="flex min-w-48 flex-wrap items-center gap-2">
        <span className="font-mono text-xs break-all">{String(getValue())}</span>
        {row.original.source_sha256 && <code title={(locale === "nl" ? "Huidige bron" : "Current source") + " · sha256:" + row.original.source_sha256} className="text-xs text-muted-foreground">sha256:{row.original.source_sha256.slice(0,12)}</code>}
        {state === "failed" && row.original.task_type === "push" && <RetryTransfer id={row.original.id} />}
        {row.original.task_type === "delete" ? <Badge variant="outline">{t("transfers.delete")}</Badge> : null}
      </span>
    ),
  };
  const repository: ColumnDef<TransferTask, unknown> = { id: "repository", accessorFn: (r) => r.repository ?? "—", header: t("transfers.col.repository") };
  const peer: ColumnDef<TransferTask, unknown> = { id: "peer", accessorKey: "peer_name", header: t("transfers.col.peer") };
  const size: ColumnDef<TransferTask, unknown> = { id: "size", accessorFn: (r) => r.size_bytes ?? 0, header: t("transfers.col.size"), cell: ({ row }) => formatBytes(row.original.size_bytes), meta: { align: "right" } };
  if (state === "waiting")
    return [item, repository, peer, size, { id: "queued", accessorKey: "created_at", header: t("transfers.col.queued"), cell: ({ row }) => date(row.original.created_at) }];
  if (state === "failed")
    return [
      item,
      repository,
      peer,
      { id: "error", accessorFn: (r) => r.error_message ?? "—", header: t("transfers.col.error"), cell: ({ getValue }) => <span className="block min-w-56 break-words">{String(getValue())}</span> },
      {
        id: "attempts",
        accessorKey: "retry_count",
        header: t("transfers.col.attempts"),
        cell: ({ row: { original: r } }) => t(r.retry_count < r.max_retries ? "transfers.attempts.again" : "transfers.attempts.done", { count: r.retry_count, max: r.max_retries }),
      },
      { id: "failed", accessorFn: (r) => r.completed_at ?? "", header: t("transfers.col.failed"), cell: ({ row }) => date(row.original.completed_at) },
    ];
  return [
    item,
    repository,
    peer,
    { id: "sent", accessorKey: "bytes_transferred", header: t("transfers.col.sent"), cell: ({ row }) => formatBytes(row.original.bytes_transferred), meta: { align: "right" } },
    {
      id: "took",
      accessorFn: (r) => took(r) ?? -1,
      header: t("transfers.col.took"),
      cell: ({ row }) => {
        const seconds = took(row.original);
        return seconds === undefined ? "—" : formatDuration(seconds);
      },
      meta: { align: "right" },
    },
    { id: "arrived", accessorFn: (r) => r.completed_at ?? "", header: t("transfers.col.arrived"), cell: ({ row }) => date(row.original.completed_at) },
  ];
}

function took(r: TransferTask): number | undefined {
  if (!r.started_at || !r.completed_at) return undefined;
  return (Date.parse(r.completed_at) - Date.parse(r.started_at)) / 1000;
}

export function TransfersPage() {
  const { t, locale } = useI18n();
  const tag = locale === "nl" ? "nl-NL" : "en-GB";
  const [tab, setTab] = useState<TransferTaskState>("waiting");
  const live = useQuery({
    queryKey: ["transfers", "live"],
    queryFn: ({ signal }) => transfers.live(signal),
    refetchInterval: LIVE_REFRESH_MS,
    staleTime: 0,
    retry: false,
  });
  const tasks = useQuery({
    queryKey: ["transfers", "tasks", tab],
    queryFn: ({ signal }) => transfers.tasks(tab, signal),
    refetchInterval: TASKS_REFRESH_MS,
    staleTime: 0,
    retry: false,
  });
  // The counts are the same for every tab: keep the last ones while another tab loads.
  const [counts, setCounts] = useState(tasks.data?.counts);
  if (tasks.data && tasks.data.counts !== counts) setCounts(tasks.data.counts);
  const rows = useMemo(() => speedRows(live.data?.history ?? [], live.data?.step_seconds ?? 10, tag), [live.data, tag]);
  const columns = useColumns(tab);

  const heading = <PageHeading title={t("transfers.title")} description={t("transfers.description")} />;
  if (!live.data)
    return (
      <section className="flex flex-col gap-6">
        {heading}
        {live.isError ? <ErrorState error={live.error} onRetry={() => void live.refetch()} /> : <Loading />}
      </section>
    );

  const { sending, receiving } = live.data;
  const nodes = transferNodes(live.data, counts);
  const total = totalCounts(counts ?? []);
  const n = (v: number) => formatCount(v, tag);
  const known = (v: ReactNode) => (counts ? v : "—");
  const running = (list: LiveTransfer[]) => (list.length === 1 ? t("transfers.kpi.one") : t("transfers.kpi.count", { count: n(list.length) }));
  const kpis: KpiStripMetric[] = [
    { id: "sending", label: t("transfers.sending"), value: perSecond(totalSpeed(sending)), subtitle: running(sending) },
    { id: "receiving", label: t("transfers.receiving"), value: perSecond(totalSpeed(receiving)), subtitle: running(receiving) },
    { id: "waiting", label: t("transfers.kpi.waiting"), value: known(n(total.waiting)), subtitle: counts ? formatBytes(total.waitingBytes) : undefined },
    {
      id: "failed",
      label: t("transfers.kpi.failed"),
      value: known(<span className={total.failed > 0 ? "text-[var(--danger)]" : undefined}>{n(total.failed)}</span>),
      subtitle: t(total.failed > 0 ? "transfers.kpi.failed.see" : "transfers.kpi.failed.none"),
    },
    { id: "completed", label: t("transfers.kpi.completed"), value: known(n(total.completed)), subtitle: counts ? t("transfers.kpi.completed.sub", { size: formatBytes(total.completedBytes) }) : undefined },
  ];
  const tabCount: Record<TransferTaskState, number> = { waiting: total.waiting, failed: total.failed, completed: total.completed };

  return (
    <section className="flex min-w-0 flex-col gap-6">
      {heading}
      <PeerSettings peers={live.data.peers} />
      {live.isError ? (
        <Alert role="status">
          <AlertDescription>{t("transfers.stale", { time: new Date(live.dataUpdatedAt).toLocaleTimeString(tag) })}</AlertDescription>
        </Alert>
      ) : null}
      <div role="group" aria-label={t("transfers.kpi")}>
        <KpiStrip className="rounded-md border max-md:grid max-md:grid-cols-2 max-md:divide-y max-md:[&>*:last-child]:col-span-2" metrics={kpis} />
      </div>

      <Section id="transfers-map" title={t("transfers.map")}>
        {nodes.length === 0 ? (
          <Empty className="border">
            <EmptyHeader>
              <EmptyTitle>{t("transfers.map.none")}</EmptyTitle>
              <EmptyDescription>{t("transfers.map.none.hint")}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <TransferMap instance={live.data.instance} nodes={nodes} now={live.data.generated_at} />
        )}
      </Section>

      <Section id="transfers-live" title={t("transfers.live")}>
        {sending.length + receiving.length === 0 ? (
          <p className="rounded-md border p-4 text-sm text-muted-foreground">{t("transfers.live.none")}</p>
        ) : (
          <Card className="gap-0 p-0">
            <ul className="divide-y" aria-label={t("transfers.live")}>
              {sending.map((x) => (
                <LiveRow key={x.id} transfer={x} to="peer" />
              ))}
              {receiving.map((x) => (
                <LiveRow key={x.id} transfer={x} to="here" />
              ))}
            </ul>
          </Card>
        )}
      </Section>

      <SpeedChart rows={rows} />

      <Section id="transfers-queue" title={t("transfers.queue")}>
        <Tabs value={tab} onValueChange={(v) => setTab(v as TransferTaskState)}>
          <TabsList variant="line" aria-label={t("transfers.queue")}>
            {STATES.map((s) => (
              <TabsTrigger key={s} value={s}>
                {t(`transfers.tab.${s}`)}
                {counts ? <span className="text-muted-foreground tabular-nums">{n(tabCount[s])}</span> : null}
              </TabsTrigger>
            ))}
          </TabsList>
          {STATES.map((s) => (
            <TabsContent key={s} value={s} className="flex flex-col gap-2 pt-4">
              {s !== tab ? null : tasks.isPending ? (
                <Loading />
              ) : !tasks.data ? (
                <ErrorState error={tasks.error} onRetry={() => void tasks.refetch()} />
              ) : (
                <>
                  <DataTable columns={columns} data={tasks.data.items} getRowId={(r) => r.id} emptyLabel={t(`transfers.empty.${s}`)} density="compact" />
                  {tasks.data.items.length >= 100 ? <p className="text-xs text-muted-foreground">{t("transfers.first", { count: 100 })}</p> : null}
                </>
              )}
            </TabsContent>
          ))}
        </Tabs>
      </Section>
      <p className="text-xs text-muted-foreground">{t("transfers.note")}</p>
    </section>
  );
}
