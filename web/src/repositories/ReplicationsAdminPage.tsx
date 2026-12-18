/**
 * `/admin/replications` (task 3.7): every replication of the local and remote
 * repositories in the header project scope, with its direction (this site
 * pushes to a target, or pulls from the upstream), schedule, enabled state and
 * last run, worst first. Filters by text, source repository, target
 * repository, direction and last status live in the URL (`q`, `source`,
 * `target`, `direction`, `status`). Run now per repository, and this site's
 * global block/unblock of push and pull replications.
 *
 * The repositories come from the repository list; their replications and
 * status are read per repository (`GET …/replications/{key}`,
 * `GET …/replication/{key}`). No API gives earlier runs, so "history" is the
 * last completed run.
 */
import { useMutation, useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { ArrowLeft, ArrowRight, Ban, CirclePlay, Play, RefreshCw } from "lucide-react";
import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { DataTable, FilterBar } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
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
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardAction, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { artifactory, queries, type ReplicationConfig, type RepoClass } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { editUrl } from "./model";
import { cronReading, ReplicationStatusBadge } from "./ReplicationsTab";
import { directionOf, filterRows, isKnownStatus, replicationRows, sortRows, STATUSES, type Direction, type ReplicationRow } from "./replicationModel";

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
const RUN = ["replication", "run"];
const CLASS: Record<string, RepoClass> = { LOCAL: "local", REMOTE: "remote" };

export function ReplicationsAdminPage() {
  const { t, locale } = useI18n();
  const client = useQueryClient();
  const [project] = useProjectScope();
  const [params, setParams] = useSearchParams();
  const [done, setDone] = useState("");
  const filter = {
    q: params.get("q") ?? "",
    source: params.get("source") ?? undefined,
    target: params.get("target") ?? undefined,
    direction: params.get("direction") === "push" || params.get("direction") === "pull" ? (params.get("direction") as Direction) : undefined,
    status: isKnownStatus(params.get("status")) ? (params.get("status") as string) : undefined,
  };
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

  const repos = useQuery(queries.repositories({ project }));
  const candidates = (repos.data?.items ?? [])
    .map((r) => ({ key: r.key, rclass: CLASS[r.type.toUpperCase()] ?? r.type.toLowerCase(), url: r.url }))
    .filter((r) => directionOf(r.rclass));
  // One list of every replication first, so only repositories that have one are read in detail
  // (the others answer 404). A server without the list falls back to reading each repository.
  const all = useQuery(queries.allReplications());
  const configured = all.isSuccess ? new Set(all.data.map((r) => r.repoKey)) : undefined;
  const configs = useQueries({
    queries: candidates.map((r) =>
      configured && !configured.has(r.key)
        ? { queryKey: [...queries.keys.replications(r.key), "none"], queryFn: () => [] as ReplicationConfig[] }
        : { ...queries.replications(r.key), enabled: !all.isPending },
    ),
  });
  const withReplications = candidates.filter((_r, i) => (configs[i]?.data?.length ?? 0) > 0);
  const statuses = useQueries({ queries: withReplications.map((r) => queries.replicationStatus(r.key)) });

  const run = useMutation({
    mutationKey: RUN,
    mutationFn: (key: string) => artifactory.runReplication(key),
    onMutate: () => setDone(""),
    onSuccess: async (_r, key) => {
      setDone(t("repl.run.done", { key }));
      await client.invalidateQueries({ queryKey: queries.keys.replicationStatus(key) });
    },
  });

  const refreshing = client.isFetching({ queryKey: queries.keys.replication }) > 0;
  const refresh = () => void client.invalidateQueries({ queryKey: queries.keys.replication });

  const { mutate: runMutate } = run;
  // Stable columns: a new cell function per render would remount the cells and drop the focus in them.
  const columns = useMemo<ColumnDef<ReplicationRow, unknown>[]>(() => [
    {
      id: "source",
      accessorKey: "source",
      header: t("repl.col.source"),
      cell: ({ row }) => {
        const r = row.original;
        return (
          <Link
            className="font-medium underline-offset-4 hover:underline"
            to={withScope(editUrl({ key: r.source, rclass: r.direction === "push" ? "local" : "remote" }, "replications"), project)}
          >
            {r.source}
          </Link>
        );
      },
    },
    {
      id: "direction",
      accessorKey: "direction",
      header: t("repl.col.direction"),
      cell: ({ row }) => {
        const push = row.original.direction === "push";
        const Icon = push ? ArrowRight : ArrowLeft;
        return (
          <span className="inline-flex items-center gap-1">
            <Icon aria-hidden="true" className="size-4" />
            {t(push ? "repl.direction.push" : "repl.direction.pull")}
          </span>
        );
      },
    },
    {
      id: "target",
      accessorFn: (r) => r.url,
      header: t("repl.col.otherEnd"),
      cell: ({ row }) => (
        <div className="flex flex-col">
          {row.original.target ? <span className="font-medium">{row.original.target}</span> : null}
          <span className="font-mono text-xs break-all text-muted-foreground">{row.original.url || "—"}</span>
        </div>
      ),
    },
    {
      id: "schedule",
      accessorKey: "cronExp",
      header: t("repl.col.schedule"),
      cell: ({ row }) => (
        <div className="flex flex-col">
          <span>{cronReading(t, row.original.cronExp)}</span>
          <span className="font-mono text-xs text-muted-foreground">{row.original.cronExp}</span>
        </div>
      ),
    },
    {
      id: "enabled",
      accessorFn: (r) => (r.enabled ? 1 : 0),
      header: t("repl.col.enabled"),
      cell: ({ row }) => (
        <StatusBadge variant={row.original.enabled ? "success" : "neutral"}>{t(row.original.enabled ? "repl.enabled" : "repl.disabled")}</StatusBadge>
      ),
    },
    { id: "status", accessorFn: (r) => r.status ?? "", header: t("repl.col.lastRun"), cell: ({ row }) => <ReplicationStatusBadge status={row.original.status} /> },
    {
      id: "completed",
      accessorFn: (r) => r.lastCompleted ?? "",
      header: t("repl.col.lastCompleted"),
      cell: ({ row }) => formatDate(row.original.lastCompleted, locale),
    },
    {
      id: "actions",
      header: t("repl.col.actions"),
      enableSorting: false,
      meta: { align: "right" },
      cell: ({ row }) => (
        <Button
          type="button"
          variant="ghost"
          size="sm"
          aria-label={t("repl.run.label", { key: row.original.source })}
          onClick={() => {
            if (client.isMutating({ mutationKey: RUN }) === 0) runMutate(row.original.source);
          }}
        >
          <Play aria-hidden="true" />
          {t("repl.run")}
        </Button>
      ),
    },
  ], [t, locale, project, client, runMutate]);

  const failed = candidates.filter((_r, i) => configs[i]?.isError);
  let body;
  if (repos.isPending || configs.some((c) => c.isPending)) body = <Loading />;
  else if (repos.isError) body = <ErrorState error={repos.error} onRetry={() => void repos.refetch()} />;
  else {
    const configMap = Object.fromEntries(candidates.map((r, i) => [r.key, configs[i]?.data]));
    const statusMap = Object.fromEntries(withReplications.map((r, i) => [r.key, statuses[i]?.data]));
    const all = replicationRows(candidates, configMap, statusMap);
    const shown = sortRows(filterRows(all, filter));
    const sources = [...new Set(all.map((r) => r.source))].sort();
    const targets = [...new Set(all.map((r) => r.target).filter(Boolean))].sort();
    body = (
      <>
        {failed.length > 0 ? (
          <Alert variant="destructive" role="alert">
            <AlertTitle>{t("repl.admin.partial", { count: failed.length })}</AlertTitle>
            <AlertDescription>
              <span>{failed.map((r) => r.key).join(", ")}</span>
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="mt-2"
                onClick={() => failed.forEach((r) => void client.invalidateQueries({ queryKey: queries.keys.replications(r.key) }))}
              >
                {t("common.retry")}
              </Button>
            </AlertDescription>
          </Alert>
        ) : null}
        {all.length === 0 ? (
          <Empty className="border">
            <EmptyHeader>
              <EmptyTitle>{t("repl.admin.empty")}</EmptyTitle>
              <EmptyDescription>{t(project ? "repl.admin.empty.project" : "repl.admin.empty.hint")}</EmptyDescription>
            </EmptyHeader>
            <EmptyContent>
              <Button asChild variant="outline">
                <Link to={withScope("/admin/repositories", project)}>{t("repl.admin.toRepositories")}</Link>
              </Button>
            </EmptyContent>
          </Empty>
        ) : (
          <>
            <FilterBar
              searchValue={filter.q}
              onSearchChange={(s) => update({ q: s || undefined })}
              searchPlaceholder={t("repl.filter.search")}
              filters={[
                { id: "source", label: t("repl.filter.source"), value: filter.source, options: sources.map((s) => ({ value: s, label: s })) },
                { id: "target", label: t("repl.filter.target"), value: filter.target, options: targets.map((s) => ({ value: s, label: s })) },
                {
                  id: "direction",
                  label: t("repl.filter.direction"),
                  value: filter.direction,
                  options: [
                    { value: "push", label: t("repl.direction.push") },
                    { value: "pull", label: t("repl.direction.pull") },
                  ],
                },
                {
                  id: "status",
                  label: t("repl.filter.status"),
                  value: filter.status,
                  options: STATUSES.map((s) => ({ value: s, label: t(`repl.status.${s}`) })),
                },
              ]}
              onFilterChange={(id, value) => update({ [id]: value })}
              onClearAll={() => update({ q: undefined, source: undefined, target: undefined, direction: undefined, status: undefined })}
              viewToggle={
                <span className="text-xs text-muted-foreground" aria-live="polite">
                  {t("repl.admin.count", { shown: shown.length, total: all.length })}
                </span>
              }
            />
            <DataTable columns={columns} data={shown} getRowId={(r) => r.id} emptyLabel={t("repl.admin.noMatch")} />
          </>
        )}
      </>
    );
  }

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("repl.admin.title")}
        description={t("repl.admin.description")}
        actions={
          <Button variant="outline" onClick={refresh} disabled={refreshing}>
            <RefreshCw aria-hidden="true" className={refreshing ? "animate-spin" : undefined} />
            {refreshing ? t("fedmon.refreshing") : t("fedmon.refresh")}
          </Button>
        }
      />
      <BlockState />
      <section aria-labelledby="repl-list" className="flex flex-col gap-3">
        <h2 id="repl-list" className="text-lg font-semibold">
          {t("repl.admin.list")}
        </h2>
        <p role="status" className="text-sm text-muted-foreground empty:hidden">
          {run.isPending ? t("repl.run.pending") : done}
        </p>
        {run.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{message(run.error)}</AlertDescription>
          </Alert>
        ) : null}
        {body}
      </section>
    </section>
  );
}

type Kind = "push" | "pull";

/** This site's global switch: push and pull replications blocked or running, each with Block/Unblock. */
function BlockState() {
  const { t } = useI18n();
  const client = useQueryClient();
  const state = useQuery(queries.replicationBlock());
  // The state is always shown; Block/Unblock only on a server that routes the switch.
  const canChange = served("POST /artifactory/api/system/replications/block");
  const [confirm, setConfirm] = useState<Kind>();
  const [done, setDone] = useState("");
  const change = useMutation({
    mutationFn: ({ kind, block }: { kind: Kind; block: boolean }) =>
      artifactory.setReplicationsBlocked(block, { push: kind === "push", pull: kind === "pull" }),
    onMutate: () => setDone(""),
    onSuccess: async (_r, { kind, block }) => {
      setDone(t(`repl.block.done.${kind}.${block ? "blocked" : "unblocked"}`));
      await client.invalidateQueries({ queryKey: queries.keys.replicationBlock });
    },
  });
  const blocked = (k: Kind) => Boolean(k === "push" ? state.data?.blockPushReplications : state.data?.blockPullReplications);

  return (
    <section aria-labelledby="repl-block" className="flex flex-col gap-3">
      <h2 id="repl-block" className="text-lg font-semibold">
        {t("repl.block.title")}
      </h2>
      {state.isPending ? (
        <Loading />
      ) : state.isError ? (
        <ErrorState error={state.error} onRetry={() => void state.refetch()} />
      ) : (
        <div className="grid gap-3 md:grid-cols-2">
          {(["push", "pull"] as const).map((k) => (
            <Card key={k} role="group" aria-labelledby={`repl-block-${k}`} className="gap-2 py-4">
              <CardHeader className="px-4">
                <CardTitle id={`repl-block-${k}`}>{t(`repl.block.${k}`)}</CardTitle>
                <CardDescription>{t(`repl.block.${k}.hint`)}</CardDescription>
                <CardAction className="flex flex-col items-end gap-2">
                  <StatusBadge variant={blocked(k) ? "warning" : "success"}>{t(blocked(k) ? "repl.block.blocked" : "repl.block.running")}</StatusBadge>
                  {!canChange ? null : blocked(k) ? (
                    <Button type="button" size="sm" variant="outline" disabled={change.isPending} onClick={() => change.mutate({ kind: k, block: false })}>
                      <CirclePlay aria-hidden="true" />
                      {t(`repl.block.unblock.${k}`)}
                    </Button>
                  ) : (
                    <Button type="button" size="sm" variant="outline" disabled={change.isPending} onClick={() => setConfirm(k)}>
                      <Ban aria-hidden="true" />
                      {t(`repl.block.block.${k}`)}
                    </Button>
                  )}
                </CardAction>
              </CardHeader>
            </Card>
          ))}
        </div>
      )}
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {done}
      </p>
      {change.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(change.error)}</AlertDescription>
        </Alert>
      ) : null}
      <AlertDialog open={confirm !== undefined} onOpenChange={(o) => !o && setConfirm(undefined)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{confirm ? t(`repl.block.block.${confirm}`) : ""}</AlertDialogTitle>
            <AlertDialogDescription>{confirm ? t(`repl.block.confirm.${confirm}`) : ""}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction onClick={() => confirm && change.mutate({ kind: confirm, block: true })}>
              {confirm ? t(`repl.block.block.${confirm}`) : ""}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}
