/**
 * `/admin/monitoring/storage` (task 9.7): binaries summary and storage
 * optimisation, file-store usage, and used space per repository as bars
 * (largest first) and a table. **Recalculate** asks the server to work the figures out again.
 *
 * `GET /artifactory/api/storageinfo` reads the figures;
 * `POST /artifactory/api/storageinfo/calculate` starts a recalculation.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { RefreshCw } from "lucide-react";
import { useMemo, useState } from "react";
import { Link } from "react-router";
import { ChartPanel } from "@indentia/ui/ops/charts/chart-panel";
import { DataTable, FilterBar } from "@indentia/ui/ops/data";
import { KpiStrip, ProgressBar } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { monitoring, queries, type StorageInfo } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { message, StatusLine } from "../settings/shared";
import { fileStoreUsage, formatPercent, optimisation, repoUsageRows, usageTone, type RepoUsageRow } from "./monitoringModel";
import { useFilterParam } from "./useFilterParam";

/** How long after a recalculation was started the figures are read again. */
export const RECALC_REREAD_MS = 3_000;

/** Repositories drawn as bars; the table lists all of them. */
const TOP_REPOS = 8;

export function StorageMonitorPage() {
  const { t } = useI18n();
  const client = useQueryClient();
  const storage = useQuery({ ...queries.storageInfo(), staleTime: 0 });
  const [done, setDone] = useState("");

  const recalc = useMutation({
    mutationFn: () => monitoring.calculateStorage(),
    onMutate: () => setDone(""),
    onSuccess: () => {
      setDone(t("storage.recalc.started"));
      void storage.refetch();
      setTimeout(() => void client.invalidateQueries({ queryKey: queries.storageInfo().queryKey }), RECALC_REREAD_MS);
    },
  });

  let body;
  if (storage.isPending) body = <Loading />;
  else if (storage.isError) body = <ErrorState error={storage.error} onRetry={() => void storage.refetch()} />;
  else body = <StorageFigures info={storage.data} />;

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("storage.title")}
        description={t("storage.description")}
        actions={
          <Button type="button" variant="outline" onClick={() => recalc.mutate()} disabled={recalc.isPending}>
            <RefreshCw aria-hidden="true" />
            {recalc.isPending ? t("storage.recalc.running") : t("storage.recalc")}
          </Button>
        }
      />
      <StatusLine text={done} />
      {recalc.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{t("storage.recalc.failed", { reason: message(recalc.error) })}</AlertDescription>
        </Alert>
      ) : null}
      {body}
    </section>
  );
}

function StorageFigures({ info }: { info: StorageInfo }) {
  const { t } = useI18n();
  const [q, setQ] = useFilterParam();
  const b = info.binariesSummary ?? {};
  const store = fileStoreUsage(info);
  const rows = useMemo(() => repoUsageRows(info), [info]);
  const needle = q.trim().toLowerCase();
  const shown = needle ? rows.filter((r) => `${r.key} ${r.packageType ?? ""} ${r.type ?? ""}`.toLowerCase().includes(needle)) : rows;
  const opt = optimisation(info);
  const num = (n: number | undefined) => (n === undefined ? "—" : n.toLocaleString());

  const columns = useMemo<ColumnDef<RepoUsageRow, unknown>[]>(
    () => [
      {
        id: "key",
        accessorKey: "key",
        header: t("storage.col.repository"),
        cell: ({ row }) => (
          <Link to={`/artifacts/${encodeURIComponent(row.original.key)}`} className="font-medium text-primary hover:underline">
            {row.original.key}
          </Link>
        ),
      },
      { id: "type", accessorKey: "type", header: t("storage.col.type"), cell: ({ row }) => row.original.type ?? "—" },
      { id: "packageType", accessorKey: "packageType", header: t("storage.col.packageType"), cell: ({ row }) => row.original.packageType ?? "—" },
      { id: "files", accessorKey: "files", header: t("storage.col.files"), cell: ({ row }) => num(row.original.files) },
      { id: "folders", accessorKey: "folders", header: t("storage.col.folders"), cell: ({ row }) => num(row.original.folders) },
      { id: "bytes", accessorKey: "bytes", header: t("storage.col.size"), cell: ({ row }) => row.original.size },
      { id: "percent", accessorKey: "percent", header: t("storage.col.percent"), cell: ({ row }) => formatPercent(row.original.percent) },
    ],
    [t],
  );

  const largest = rows.filter((r) => r.bytes > 0).slice(0, TOP_REPOS);

  return (
    <>
      <div role="group" aria-label={t("storage.kpis")}>
        <KpiStrip
          className="rounded-md border"
          metrics={[
            { id: "binaries", label: t("storage.kpi.binariesCount"), value: b.binariesCount ?? "—" },
            { id: "binariesSize", label: t("storage.kpi.binariesSize"), value: b.binariesSize ?? "—" },
            { id: "artifactsCount", label: t("storage.kpi.artifactsCount"), value: b.artifactsCount ?? "—", subtitle: b.itemsCount ? t("storage.kpi.items", { n: b.itemsCount }) : undefined },
            { id: "artifactsSize", label: t("storage.kpi.artifactsSize"), value: b.artifactsSize ?? "—" },
            { id: "optimisation", label: t("storage.kpi.optimisation"), value: formatPercent(opt), subtitle: t("storage.kpi.optimisation.hint") },
          ]}
        />
      </div>

      <Card>
        <CardHeader>
          <CardTitle>
            <h2>{t("storage.fileStore")}</h2>
          </CardTitle>
          <CardDescription>{store?.type ? t("storage.fileStore.type", { type: store.type }) : t("storage.fileStore.unknown")}</CardDescription>
        </CardHeader>
        <CardContent className="flex flex-col gap-3">
          {store ? (
            <>
              {store.percent !== undefined ? <ProgressBar value={store.percent} label={t("storage.fileStore.used")} tone={usageTone(store.percent)} /> : null}
              <dl className="grid grid-cols-3 gap-2 text-sm">
                {(
                  [
                    ["storage.fileStore.usedSpace", store.used],
                    ["storage.fileStore.freeSpace", store.free],
                    ["storage.fileStore.totalSpace", store.total],
                  ] as const
                ).map(([key, value]) => (
                  <div key={key}>
                    <dt className="text-muted-foreground">{t(key)}</dt>
                    <dd className="font-medium tabular-nums">{value ?? "—"}</dd>
                  </div>
                ))}
              </dl>
            </>
          ) : (
            <p className="text-sm text-muted-foreground">{t("storage.fileStore.none")}</p>
          )}
        </CardContent>
      </Card>

      <section aria-labelledby="storage-repos" className="flex flex-col gap-3">
        <h2 id="storage-repos" className="text-lg font-semibold">
          {t("storage.repositories")}
        </h2>
        {rows.length === 0 ? (
          <Empty className="border">
            <EmptyHeader>
              <EmptyTitle>{t("storage.empty")}</EmptyTitle>
              <EmptyDescription>{t("storage.empty.hint")}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <>
            {/* No treemap without the chart peer (UI-GAPS.md 9.7): the largest repositories as bars, the table has them all. */}
            <ChartPanel title={t("storage.chart")} subtitle={t("storage.chart.hint", { n: TOP_REPOS })} empty={largest.length === 0} emptyMessage={t("storage.chart.empty")}>
              <ul className="flex flex-col gap-3">
                {largest.map((r) => (
                  <li key={r.key}>
                    <ProgressBar value={r.percent ?? 0} label={t("storage.chart.bar", { repo: r.key, size: r.size })} tone="info" />
                  </li>
                ))}
              </ul>
            </ChartPanel>
            <FilterBar
              searchValue={q}
              onSearchChange={setQ}
              searchPlaceholder={t("storage.filter")}
              viewToggle={
                <span className="text-xs text-muted-foreground" aria-live="polite">
                  {t("settings.count", { shown: shown.length, total: rows.length })}
                </span>
              }
            />
            <DataTable columns={columns} data={shown} getRowId={(r) => r.key} emptyLabel={t("settings.noMatch")} />
          </>
        )}
      </section>
    </>
  );
}
