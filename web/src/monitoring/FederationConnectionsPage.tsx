/**
 * `/admin/monitoring/federation/:key/connections` (task 3.6): one federated
 * repository's binary tasks in progress and failed, metadata status, members
 * with their worst outgoing status (reconnect one or all), the metadata event
 * connections (details in a drawer) and the failed binary tasks (replay or
 * delete one or all).
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { ArrowLeft, PlugZap, RefreshCw, RotateCcw, Trash2 } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { Link, useParams } from "react-router";
import { DataTable, DetailDrawer } from "@indentia/ui/ops/data";
import { KpiStrip } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@indentia/ui/primitives/alert-dialog";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { artifactory, queries, type FederationBinaryFailure, type FederationConnection, type FederationMemberState } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { formatLag, isCurrentMember } from "../repositories/federationModel";
import { useSiteBase } from "../repositories/useSiteBase";
import { MirrorStatus } from "./MirrorStatus";

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
const mono = (s: string) => <span className="font-mono text-xs break-all">{s}</span>;

type Action =
  | { kind: "reconnect"; memberUrl?: string }
  | { kind: "replay"; ids?: string[] }
  | { kind: "delete"; ids?: string[] };

export function FederationConnectionsPage() {
  const { key = "" } = useParams();
  const { t, locale } = useI18n();
  const client = useQueryClient();
  const [project] = useProjectScope();
  const base = useSiteBase();
  // The per-repository monitor (binary task counters) only where this server routes it.
  const monitor = useQuery({ ...queries.federationRepoMonitor(key), enabled: served("GET /artifactory/api/federation/status/repo/:p") });
  const connections = useQuery(queries.federationConnections(key));
  const failures = useQuery(queries.federationFailures(key));
  const [drawer, setDrawer] = useState<FederationConnection | undefined>();
  const [confirmDelete, setConfirmDelete] = useState<string[] | "all" | undefined>();
  const [done, setDone] = useState("");
  // The drawer is not modal: move focus into it when it opens and back to the row's Details button when it closes.
  const drawerRef = useRef<HTMLDivElement>(null);
  // Table cells re-render with new nodes, so the opener is found again by its connection id.
  const openerId = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (drawer) drawerRef.current?.querySelector<HTMLElement>("button")?.focus();
    else if (openerId.current)
      document.querySelector<HTMLElement>(`[data-connection-details="${CSS.escape(openerId.current)}"]`)?.focus();
  }, [drawer]);

  const refreshing = client.isFetching({ queryKey: queries.keys.federationMonitor }) > 0;
  const refresh = () => void client.invalidateQueries({ queryKey: queries.keys.federationMonitor });

  // Replaying and deleting failed binary tasks, each only on a server that routes it.
  const canReplay = served("PUT /artifactory/api/federation/binaries/failures/replay");
  const canDelete = served("DELETE /artifactory/api/federation/binaries/failures/delete");

  const action = useMutation({
    mutationFn: (a: Action) => {
      if (a.kind === "reconnect") return artifactory.federationReconnect(key, a.memberUrl);
      if (a.kind === "replay") return artifactory.federationReplayFailures(key, a.ids);
      return artifactory.federationDeleteFailures(key, a.ids);
    },
    onMutate: () => setDone(""),
    onSuccess: async (_r, a) => {
      const count = a.kind === "reconnect" ? 0 : (a.ids?.length ?? failures.data?.length ?? 0);
      if (a.kind === "reconnect") setDone(t("fedmon.reconnect.done", { target: a.memberUrl ?? t("fedmon.reconnect.all") }));
      else setDone(t(a.kind === "replay" ? "fedmon.replay.done" : "fedmon.delete.done", { count }));
      await client.invalidateQueries({ queryKey: queries.keys.federationMonitor });
    },
  });
  const busy = action.isPending;

  const memberColumns: ColumnDef<FederationMemberState, unknown>[] = [
    {
      id: "url",
      accessorKey: "url",
      header: t("fedmon.col.member"),
      cell: ({ row }) => (
        <span className="flex flex-wrap items-center gap-2">
          {mono(row.original.url)}
          {isCurrentMember(row.original.url, base) ? <Badge variant="secondary">{t("fed.member.current")}</Badge> : null}
        </span>
      ),
    },
    {
      id: "worst",
      accessorKey: "worstOutgoingStatus",
      header: t("fedmon.col.worstOutgoing"),
      cell: ({ row }) => <MirrorStatus status={row.original.worstOutgoingStatus} />,
    },
    {
      id: "actions",
      header: t("fedmon.col.actions"),
      enableSorting: false,
      cell: ({ row }) =>
        isCurrentMember(row.original.url, base) ? null : (
          <Button
            size="sm"
            variant="outline"
            disabled={busy}
            aria-label={t("fedmon.reconnect.member", { url: row.original.url })}
            onClick={() => action.mutate({ kind: "reconnect", memberUrl: row.original.url })}
          >
            <PlugZap aria-hidden="true" />
            {t("fedmon.reconnect")}
          </Button>
        ),
    },
  ];

  const connectionColumns: ColumnDef<FederationConnection, unknown>[] = [
    { id: "source", accessorKey: "source", header: t("fedmon.col.source"), cell: ({ row }) => mono(row.original.source) },
    { id: "target", accessorKey: "target", header: t("fedmon.col.target"), cell: ({ row }) => mono(row.original.target) },
    { id: "status", accessorKey: "status", header: t("fedmon.col.status"), cell: ({ row }) => <MirrorStatus status={row.original.status} /> },
    { id: "latency", accessorFn: (r) => r.latencyMs ?? -1, header: t("fedmon.col.latency"), cell: ({ row }) => formatLag(row.original.latencyMs, locale) },
    { id: "queued", accessorFn: (r) => r.queuedEvents ?? 0, header: t("fedmon.col.queued"), cell: ({ getValue }) => Number(getValue()).toLocaleString(locale), meta: { align: "right" } },
    {
      id: "details",
      header: t("fedmon.col.actions"),
      enableSorting: false,
      cell: ({ row }) => (
        <Button size="sm" variant="ghost" aria-label={t("fedmon.details.of", { url: row.original.target })} data-connection-details={row.original.id}
          onClick={() => {
            openerId.current = row.original.id;
            setDrawer(row.original);
          }}
        >
          {t("fedmon.details")}
        </Button>
      ),
    },
  ];

  const failureColumns: ColumnDef<FederationBinaryFailure, unknown>[] = [
    { id: "path", accessorKey: "path", header: t("fedmon.col.path"), cell: ({ row }) => mono(row.original.path) },
    { id: "member", accessorKey: "memberUrl", header: t("fedmon.col.member"), cell: ({ row }) => mono(row.original.memberUrl) },
    { id: "error", accessorFn: (r) => r.error ?? "", header: t("fedmon.col.error") },
    { id: "failedAt", accessorFn: (r) => r.failedAt ?? "", header: t("fedmon.col.failedAt"), cell: ({ row }) => formatDate(row.original.failedAt, locale) },
    { id: "attempts", accessorFn: (r) => r.attempts ?? 0, header: t("fedmon.col.attempts"), meta: { align: "right" } },
    {
      id: "actions",
      header: t("fedmon.col.actions"),
      enableSorting: false,
      cell: ({ row }) => (
        <span className="flex gap-1">
          {canReplay ? (
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              aria-label={t("fedmon.replay.one", { path: row.original.path })}
              onClick={() => action.mutate({ kind: "replay", ids: [row.original.id] })}
            >
              <RotateCcw aria-hidden="true" />
              {t("fedmon.replay")}
            </Button>
          ) : null}
          {canDelete ? (
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              aria-label={t("fedmon.delete.one", { path: row.original.path })}
              onClick={() => setConfirmDelete([row.original.id])}
            >
              <Trash2 aria-hidden="true" />
              {t("fedmon.delete")}
            </Button>
          ) : null}
        </span>
      ),
    },
  ];

  // An unknown repository (404) or a server error on the main query replaces the page body.
  if (monitor.isError)
    return (
      <section className="flex flex-col gap-6">
        <PageHeading title={t("fedmon.connections.title", { key })} actions={<BackLink project={project} />} />
        <ErrorState error={monitor.error} onRetry={() => void monitor.refetch()} />
      </section>
    );

  const m = monitor.data;
  const failureCount = failures.data?.length ?? 0;
  const deleteCount = confirmDelete === "all" ? failureCount : (confirmDelete?.length ?? 0);

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("fedmon.connections.title", { key })}
        description={t("fedmon.connections.description")}
        actions={
          <span className="flex flex-wrap gap-2">
            <BackLink project={project} />
            <Button variant="outline" onClick={refresh} disabled={refreshing}>
              <RefreshCw aria-hidden="true" className={refreshing ? "animate-spin" : undefined} />
              {refreshing ? t("fedmon.refreshing") : t("fedmon.refresh")}
            </Button>
            <Button onClick={() => action.mutate({ kind: "reconnect" })} disabled={busy}>
              <PlugZap aria-hidden="true" />
              {t("fedmon.reconnectAll")}
            </Button>
          </span>
        }
      />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {busy ? t("fedmon.working") : done}
      </p>
      {action.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(action.error)}</AlertDescription>
        </Alert>
      ) : null}
      {m ? (
        <KpiStrip
          dense
          metrics={[
            { id: "progress", label: t("fed.status.inProgress"), value: (m.binaryTasksInProgress ?? 0).toLocaleString(locale) },
            { id: "failed", label: t("fed.status.failed"), value: (m.binaryTasksFailed ?? 0).toLocaleString(locale) },
            {
              id: "metadata",
              label: t("fedmon.metadataStatus"),
              value: <MirrorStatus status={m.metadataStatus} />,
              subtitle: m.lastEventTime ? `${t("fedmon.col.lastEvent")}: ${formatDate(m.lastEventTime, locale)}` : undefined,
            },
          ]}
        />
      ) : (
        <Loading />
      )}

      <Section id="fedmon-members" title={t("fedmon.members")}>
        {connections.isPending ? (
          <Loading />
        ) : connections.isError ? (
          <ErrorState error={connections.error} onRetry={() => void connections.refetch()} />
        ) : (
          <DataTable columns={memberColumns} data={connections.data.members ?? []} getRowId={(r) => r.url} emptyLabel={t("fedmon.members.empty")} density="compact" />
        )}
      </Section>

      <Section id="fedmon-connections" title={t("fedmon.connections")}>
        {connections.isPending ? (
          <Loading />
        ) : connections.isError ? null : (
          <DataTable
            columns={connectionColumns}
            data={connections.data.connections ?? []}
            getRowId={(r) => r.id}
            emptyLabel={t("fedmon.connections.empty")}
            density="compact"
          />
        )}
      </Section>

      <Section
        id="fedmon-failures"
        title={t("fedmon.failures")}
        actions={
          failureCount > 0 && (canReplay || canDelete) ? (
            <span className="flex gap-2">
              {canReplay ? (
                <Button size="sm" variant="outline" disabled={busy} onClick={() => action.mutate({ kind: "replay" })}>
                  <RotateCcw aria-hidden="true" />
                  {t("fedmon.replayAll")}
                </Button>
              ) : null}
              {canDelete ? (
                <Button size="sm" variant="outline" disabled={busy} onClick={() => setConfirmDelete("all")}>
                  <Trash2 aria-hidden="true" />
                  {t("fedmon.deleteAll")}
                </Button>
              ) : null}
            </span>
          ) : null
        }
      >
        {failures.isPending ? (
          <Loading />
        ) : failures.isError ? (
          <ErrorState error={failures.error} onRetry={() => void failures.refetch()} />
        ) : (
          <DataTable columns={failureColumns} data={failures.data} getRowId={(r) => r.id} emptyLabel={t("fedmon.failures.empty")} density="compact" />
        )}
      </Section>

      <div ref={drawerRef} className="contents" onKeyDown={(e) => e.key === "Escape" && setDrawer(undefined)}>
        <DetailDrawer
          open={drawer !== undefined}
          onClose={() => setDrawer(undefined)}
          title={t("fedmon.drawer.title")}
          width={440}
        >
          {drawer ? (
            <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-2 p-4 text-sm">
              <dt className="text-muted-foreground">{t("fedmon.col.source")}</dt>
              <dd>{mono(drawer.source)}</dd>
              <dt className="text-muted-foreground">{t("fedmon.col.target")}</dt>
              <dd>{mono(drawer.target)}</dd>
              <dt className="text-muted-foreground">{t("fedmon.col.status")}</dt>
              <dd>
                <MirrorStatus status={drawer.status} />
              </dd>
              <dt className="text-muted-foreground">{t("fedmon.col.latency")}</dt>
              <dd>{formatLag(drawer.latencyMs, locale)}</dd>
              <dt className="text-muted-foreground">{t("fedmon.col.queued")}</dt>
              <dd>{(drawer.queuedEvents ?? 0).toLocaleString(locale)}</dd>
              <dt className="text-muted-foreground">{t("fedmon.col.lastEvent")}</dt>
              <dd>{formatDate(drawer.lastEventTime, locale)}</dd>
              {drawer.error ? (
                <>
                  <dt className="text-muted-foreground">{t("fedmon.drawer.error")}</dt>
                  <dd>{drawer.error}</dd>
                </>
              ) : null}
            </dl>
          ) : null}
        </DetailDrawer>
      </div>

      <AlertDialog open={confirmDelete !== undefined} onOpenChange={(o) => !o && setConfirmDelete(undefined)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("fedmon.delete.title", { count: deleteCount })}</AlertDialogTitle>
            <AlertDialogDescription>{t("fedmon.delete.description")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => action.mutate({ kind: "delete", ids: confirmDelete === "all" ? undefined : confirmDelete })}
            >
              {t("fedmon.delete")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

function BackLink({ project }: { project: string | undefined }) {
  const { t } = useI18n();
  return (
    <Button asChild variant="ghost">
      <Link to={withScope("/admin/monitoring/federation", project)}>
        <ArrowLeft aria-hidden="true" />
        {t("fedmon.back")}
      </Link>
    </Button>
  );
}

function Section({ id, title, actions, children }: { id: string; title: string; actions?: ReactNode; children: ReactNode }) {
  return (
    <section aria-labelledby={id} className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id={id} className="text-lg font-semibold">
          {title}
        </h2>
        {actions}
      </div>
      {children}
    </section>
  );
}
