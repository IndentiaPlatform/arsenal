/**
 * `/admin/cleanup` (task 9.9): cleanup policies for packages, builds and
 * release bundles (v2). **Policies** tab: table with kind, project, what is
 * deleted, schedule and an enabled switch; Run now (confirmed), Dry run, Edit
 * and Delete (confirmed) per policy; Create policy per kind. **Runs** tab:
 * run history newest first, read again while a run is going, with the summary
 * report and the report download per run. Stop all runs and Disable all
 * policies are confirmed. The tab is kept in `?tab=`, filters in `?q=`,
 * `?type=` and `?policy=`, the header project scope in `?project=`.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Ban, Download, FileText, FlaskConical, Pencil, Play, Plus, Recycle, Square, Trash2 } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router";
import { formatBytes } from "@indentia/ui/file-browser";
import { DataTable } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@indentia/ui/primitives/dropdown-menu";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Switch } from "@indentia/ui/primitives/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { cleanup, POLICY_KINDS, type CleanupReportLine, type CleanupRun, type PolicyKind } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { saveFile } from "../builds/RunTabs";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { describeCron } from "../repositories/replicationModel";
import { ConfirmRemove } from "../security/keysShared";
import { message, StatusLine } from "../settings/shared";
import {
  anyRunning,
  conditionSummary,
  filterPolicies,
  filterRuns,
  isPolicyKind,
  readPolicies,
  readRuns,
  reportFileName,
  runState,
  scopedPolicies,
  policyKind,
  type PolicyRow,
  type RunState,
} from "./model";

export const cleanupKeys = {
  policies: ["cleanup", "policies"] as const,
  runs: ["cleanup", "runs"] as const,
};

export const KIND_LABEL: Record<PolicyKind, MessageKey> = {
  packages: "cleanup.kind.packages",
  builds: "cleanup.kind.builds",
  bundles: "cleanup.kind.bundles",
};

const RUN_STATE: Record<RunState, { variant: "success" | "warning" | "critical" | "neutral"; key: MessageKey }> = {
  running: { variant: "warning", key: "cleanup.run.running" },
  completed: { variant: "success", key: "cleanup.run.completed" },
  failed: { variant: "critical", key: "cleanup.run.failed" },
  stopped: { variant: "neutral", key: "cleanup.run.stopped" },
  unknown: { variant: "neutral", key: "cleanup.run.unknown" },
};

/** `/admin/cleanup/new/<kind>` or `/admin/cleanup/<kind>/<key>`. */
export const policyEditPath = (kind: PolicyKind, key?: string) => (key ? `/admin/cleanup/${kind}/${encodeURIComponent(key)}` : `/admin/cleanup/new/${kind}`);

function CreatePolicyMenu() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [project] = useProjectScope();
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger asChild>
        <Button type="button">
          <Plus aria-hidden="true" />
          {t("cleanup.create")}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        {POLICY_KINDS.map((k) => (
          <DropdownMenuItem key={k} onSelect={() => navigate(withScope(policyEditPath(k), project))}>
            {t(KIND_LABEL[k])}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

type GlobalAction = "stopAll" | "disableAll";

export function CleanupPage() {
  const { t } = useI18n();
  const client = useQueryClient();
  const [params, setParams] = useSearchParams();
  const tab = params.get("tab") === "runs" ? "runs" : "policies";
  const saved = (useLocation().state as { done?: string } | null)?.done;
  const [done, setDone] = useState(() => (saved ? t("cleanup.saved", { key: saved }) : ""));
  const [confirm, setConfirm] = useState<GlobalAction>();
  const global = useMutation({
    mutationFn: async (a: string) => {
      if (a !== "stopAll") return cleanup.disableAll();
      // No stop-all route: stop each run that is still running.
      const running = readRuns(await cleanup.runs()).filter((r) => runState(r) === "running");
      return cleanup.stopAll(running.map((r) => r.runId));
    },
    onSuccess: async (_r, a) => {
      setDone(t(a === "stopAll" ? "cleanup.stopAll.done" : "cleanup.disableAll.done"));
      setConfirm(undefined);
      await client.invalidateQueries({ queryKey: ["cleanup"] });
    },
  });
  const open = (a: GlobalAction) => {
    global.reset();
    setConfirm(a);
  };
  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("cleanup.title")}
        description={t("cleanup.description")}
        actions={
          <div className="flex flex-wrap gap-2">
            <Button type="button" variant="outline" onClick={() => open("stopAll")}>
              <Square aria-hidden="true" />
              {t("cleanup.stopAll")}
            </Button>
            <Button type="button" variant="outline" onClick={() => open("disableAll")}>
              <Ban aria-hidden="true" />
              {t("cleanup.disableAll")}
            </Button>
            <CreatePolicyMenu />
          </div>
        }
      />
      <StatusLine text={done} />
      <Tabs
        value={tab}
        onValueChange={(v) =>
          setParams(
            (p) => {
              if (v === "policies") p.delete("tab");
              else p.set("tab", v);
              return p;
            },
            { replace: true },
          )
        }
      >
        <TabsList variant="line" aria-label={t("cleanup.tabs")}>
          <TabsTrigger value="policies">{t("cleanup.tab.policies")}</TabsTrigger>
          <TabsTrigger value="runs">{t("cleanup.tab.runs")}</TabsTrigger>
        </TabsList>
        <TabsContent value="policies" className="pt-2">
          <PoliciesTab setDone={setDone} />
        </TabsContent>
        <TabsContent value="runs" className="pt-2">
          <RunsTab />
        </TabsContent>
      </Tabs>
      <ConfirmRemove
        target={confirm}
        title={t(confirm === "stopAll" ? "cleanup.stopAll.title" : "cleanup.disableAll.title")}
        description={t(confirm === "stopAll" ? "cleanup.stopAll.description" : "cleanup.disableAll.description")}
        confirmLabel={t(confirm === "stopAll" ? "cleanup.stopAll" : "cleanup.disableAll")}
        mutation={global}
        onClose={() => setConfirm(undefined)}
      />
    </section>
  );
}

/** A `?name=` search parameter and a setter that replaces the history entry. */
function useParam(name: string): [string, (v: string) => void] {
  const [params, setParams] = useSearchParams();
  const set = (v: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (v) p.set(name, v);
        else p.delete(name);
        return p;
      },
      { replace: true },
    );
  return [params.get(name) ?? "", set];
}

type RowAction = { kind: "run" | "remove"; policy: PolicyRow };

function PoliciesTab({ setDone }: { setDone: (s: string) => void }) {
  const { t } = useI18n();
  const id = useId();
  const client = useQueryClient();
  const [project] = useProjectScope();
  const [q, setQ] = useParam("q");
  const [type, setType] = useParam("type");
  const kind = isPolicyKind(type) ? type : undefined;
  const list = useQuery({ queryKey: cleanupKeys.policies, queryFn: ({ signal }) => cleanup.view(signal), staleTime: 0 });
  const [action, setAction] = useState<RowAction>();
  const [actionError, setActionError] = useState("");
  const all = useMemo(() => scopedPolicies(readPolicies(list.data), project), [list.data, project]);
  const rows = filterPolicies(all, q, kind);
  const refresh = () => client.invalidateQueries({ queryKey: ["cleanup"] });

  const run = useMutation({
    mutationFn: ({ policy, dryRun }: { policy: PolicyRow; dryRun: boolean }) => cleanup.run(policy.kind, policy.key, dryRun),
    onMutate: () => setActionError(""),
    onSuccess: async (_r, { policy, dryRun }) => {
      setDone(t(dryRun ? "cleanup.dryRun.started" : "cleanup.run.started", { key: policy.key }));
      setAction(undefined);
      await refresh();
    },
    onError: (e, { dryRun }) => {
      if (dryRun) setActionError(message(e));
    },
  });
  const toggle = useMutation({
    mutationFn: ({ policy, enabled }: { policy: PolicyRow; enabled: boolean }) => cleanup.enablement(policy.kind, policy.key, enabled),
    onMutate: () => setActionError(""),
    onSuccess: async (_r, { policy, enabled }) => {
      setDone(t(enabled ? "cleanup.enabled.done" : "cleanup.disabled.done", { key: policy.key }));
      await refresh();
    },
    onError: (e) => setActionError(message(e)),
  });
  const remove = useMutation({
    mutationFn: (key: string) => {
      const p = all.find((x) => x.key === key);
      return p ? cleanup.remove(p.kind, p.key) : Promise.resolve(undefined);
    },
    onSuccess: async (_r, key) => {
      setDone(t("cleanup.removed", { key }));
      setAction(undefined);
      await refresh();
    },
  });
  const { mutate: startRun, reset: resetRun } = run;
  const { mutate: setEnabled } = toggle;
  const { reset: resetRemove } = remove;
  const busy = toggle.isPending ? toggle.variables?.policy.key : run.isPending ? run.variables?.policy.key : undefined;

  const columns = useMemo<ColumnDef<PolicyRow, unknown>[]>(
    () => [
      {
        id: "key",
        accessorFn: (p) => p.key,
        header: t("cleanup.col.policy"),
        cell: ({ row }) => (
          <div className="flex flex-col">
            <Link className="font-medium underline-offset-4 hover:underline" to={policyEditPath(row.original.kind, row.original.key)}>
              {row.original.key}
            </Link>
            {row.original.description ? <span className="text-xs text-muted-foreground">{row.original.description}</span> : null}
          </div>
        ),
      },
      {
        id: "kind",
        accessorFn: (p) => p.kind,
        header: t("cleanup.col.kind"),
        cell: ({ row }) => <Badge variant="secondary">{t(KIND_LABEL[row.original.kind])}</Badge>,
      },
      { id: "project", accessorFn: (p) => p.projectKey ?? "", header: t("cleanup.col.project"), cell: ({ row }) => row.original.projectKey || t("cleanup.global") },
      {
        id: "conditions",
        header: t("cleanup.col.conditions"),
        enableSorting: false,
        cell: ({ row }) => {
          const c = conditionSummary(row.original, row.original.kind);
          const parts = [
            c.created ? t("cleanup.cond.created", { n: c.created }) : "",
            c.downloaded ? t("cleanup.cond.downloaded", { n: c.downloaded }) : "",
            c.keep ? t("cleanup.cond.keep", { n: c.keep }) : "",
          ].filter(Boolean);
          return <span className="text-sm">{parts.join(" · ") || "—"}</span>;
        },
      },
      {
        id: "schedule",
        accessorFn: (p) => p.cronExp ?? "",
        header: t("cleanup.col.schedule"),
        cell: ({ row }) => {
          const cron = row.original.cronExp ?? "";
          const r = describeCron(cron);
          return cron ? (
            <div className="flex flex-col">
              <span>{t(r.key, r.vars)}</span>
              <code className="text-xs text-muted-foreground">{cron}</code>
            </div>
          ) : (
            t("cleanup.manual")
          );
        },
      },
      {
        id: "enabled",
        accessorFn: (p) => (p.enabled ? 1 : 0),
        header: t("cleanup.col.enabled"),
        cell: ({ row }) => (
          <Switch
            checked={row.original.enabled === true}
            disabled={busy === row.original.key}
            aria-label={t("cleanup.enabled.label", { key: row.original.key })}
            onCheckedChange={(enabled) => setEnabled({ policy: row.original, enabled })}
          />
        ),
      },
      {
        id: "actions",
        header: t("cleanup.col.actions"),
        enableSorting: false,
        meta: { align: "right" },
        cell: ({ row }) => {
          const p = row.original;
          return (
            <div className="flex flex-wrap justify-end gap-1">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={busy === p.key}
                aria-label={t("cleanup.runNow.label", { key: p.key })}
                onClick={() => {
                  resetRun();
                  setAction({ kind: "run", policy: p });
                }}
              >
                <Play aria-hidden="true" />
                {t("cleanup.runNow")}
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={busy === p.key}
                aria-label={t("cleanup.dryRun.label", { key: p.key })}
                onClick={() => startRun({ policy: p, dryRun: true })}
              >
                <FlaskConical aria-hidden="true" />
                {t("cleanup.dryRun")}
              </Button>
              <Button asChild variant="ghost" size="sm">
                <Link to={policyEditPath(p.kind, p.key)} aria-label={t("cleanup.edit.label", { key: p.key })}>
                  <Pencil aria-hidden="true" />
                  {t("cleanup.edit")}
                </Link>
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                aria-label={t("cleanup.remove.label", { key: p.key })}
                onClick={() => {
                  resetRemove();
                  setAction({ kind: "remove", policy: p });
                }}
              >
                <Trash2 aria-hidden="true" />
                {t("keys.remove")}
              </Button>
            </div>
          );
        },
      },
    ],
    [t, busy, setEnabled, startRun, resetRun, resetRemove],
  );

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (all.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <Recycle aria-hidden="true" />
          </EmptyMedia>
          <EmptyTitle>{t("cleanup.empty")}</EmptyTitle>
          <EmptyDescription>{t("cleanup.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <CreatePolicyMenu />
        </EmptyContent>
      </Empty>
    );
  else if (rows.length === 0) body = <p className="p-6 text-sm text-muted-foreground">{t("cleanup.noMatch")}</p>;
  else body = <DataTable columns={columns} data={rows} getRowId={(p) => `${p.kind}:${p.key}`} />;

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-end gap-3">
        <Field className="w-64">
          <FieldLabel htmlFor={`${id}-q`}>{t("cleanup.filter")}</FieldLabel>
          <Input id={`${id}-q`} type="search" value={q} onChange={(e) => setQ(e.target.value)} />
        </Field>
        <Field className="w-56">
          <FieldLabel htmlFor={`${id}-type`}>{t("cleanup.col.kind")}</FieldLabel>
          <NativeSelect id={`${id}-type`} value={kind ?? ""} onChange={(e) => setType(e.target.value)}>
            <NativeSelectOption value="">{t("cleanup.kind.all")}</NativeSelectOption>
            {POLICY_KINDS.map((k) => (
              <NativeSelectOption key={k} value={k}>
                {t(KIND_LABEL[k])}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </Field>
      </div>
      {actionError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{actionError}</AlertDescription>
        </Alert>
      ) : null}
      {body}
      <ConfirmRemove
        target={action?.kind === "run" ? action.policy.key : undefined}
        title={t("cleanup.runNow.title", { key: action?.policy.key ?? "" })}
        description={t("cleanup.runNow.description")}
        confirmLabel={t("cleanup.runNow")}
        mutation={{ ...run, mutate: () => action && startRun({ policy: action.policy, dryRun: false }) }}
        onClose={() => setAction(undefined)}
      />
      <ConfirmRemove
        target={action?.kind === "remove" ? action.policy.key : undefined}
        title={t("cleanup.remove.title", { key: action?.policy.key ?? "" })}
        description={t("cleanup.remove.description")}
        mutation={remove}
        onClose={() => setAction(undefined)}
      />
    </div>
  );
}

function RunsTab() {
  const { t, locale } = useI18n();
  const id = useId();
  const [policy, setPolicy] = useParam("policy");
  const list = useQuery({
    queryKey: cleanupKeys.runs,
    queryFn: ({ signal }) => cleanup.runs(signal),
    staleTime: 0,
    refetchInterval: (query) => (anyRunning(readRuns(query.state.data)) ? 5000 : false),
  });
  const [summaryOf, setSummaryOf] = useState<CleanupRun>();
  const [downloadError, setDownloadError] = useState("");
  const all = useMemo(() => readRuns(list.data), [list.data]);
  const runs = filterRuns(all, policy);
  const policyKeys = [...new Set(all.map((r) => r.policyKey ?? "").filter(Boolean))].sort();
  const download = useMutation({
    mutationFn: async (r: CleanupRun) => saveFile(await cleanup.report(r.runId), reportFileName(r)),
    onMutate: () => setDownloadError(""),
    onError: (e, r) => setDownloadError(t("cleanup.report.failed", { id: r.runId, reason: message(e) })),
  });
  const { mutate: startDownload } = download;
  const downloading = download.isPending ? download.variables?.runId : undefined;

  const columns = useMemo<ColumnDef<CleanupRun, unknown>[]>(
    () => [
      { id: "policy", accessorFn: (r) => r.policyKey ?? "", header: t("cleanup.col.policy"), cell: ({ row }) => <span className="font-medium">{row.original.policyKey || "—"}</span> },
      {
        id: "kind",
        accessorFn: (r) => r.policyType ?? "",
        header: t("cleanup.col.kind"),
        cell: ({ row }) => {
          const k = policyKind(row.original);
          return k ? t(KIND_LABEL[k]) : (row.original.policyType ?? "—");
        },
      },
      {
        id: "mode",
        accessorFn: (r) => (r.dryRun ? 1 : 0),
        header: t("cleanup.col.mode"),
        cell: ({ row }) => <Badge variant={row.original.dryRun ? "outline" : "secondary"}>{t(row.original.dryRun ? "cleanup.dryRun" : "cleanup.mode.delete")}</Badge>,
      },
      {
        id: "state",
        accessorFn: (r) => runState(r),
        header: t("cleanup.col.state"),
        cell: ({ row }) => {
          const s = RUN_STATE[runState(row.original)];
          return (
            <StatusBadge variant={s.variant} textCase="normal">
              {t(s.key)}
            </StatusBadge>
          );
        },
      },
      { id: "started", accessorFn: (r) => r.startTime ?? "", header: t("cleanup.col.started"), cell: ({ row }) => formatDate(row.original.startTime, locale) },
      { id: "ended", accessorFn: (r) => r.endTime ?? "", header: t("cleanup.col.ended"), cell: ({ row }) => formatDate(row.original.endTime, locale) },
      {
        id: "items",
        accessorFn: (r) => r.deletedItems ?? -1,
        header: t("cleanup.col.items"),
        meta: { align: "right" },
        cell: ({ row }) => (row.original.deletedItems === undefined ? "—" : row.original.deletedItems.toLocaleString(locale)),
      },
      {
        id: "size",
        accessorFn: (r) => r.deletedBytes ?? -1,
        header: t("cleanup.col.size"),
        meta: { align: "right" },
        cell: ({ row }) => (row.original.deletedBytes === undefined ? "—" : formatBytes(row.original.deletedBytes)),
      },
      {
        id: "actions",
        header: t("cleanup.col.actions"),
        enableSorting: false,
        meta: { align: "right" },
        cell: ({ row }) => {
          const r = row.original;
          return (
            <div className="flex justify-end gap-1">
              <Button type="button" variant="ghost" size="sm" aria-label={t("cleanup.summary.label", { id: r.runId })} onClick={() => setSummaryOf(r)}>
                <FileText aria-hidden="true" />
                {t("cleanup.summary")}
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={runState(r) === "running" || downloading === r.runId}
                aria-label={t("cleanup.report.label", { id: r.runId })}
                onClick={() => startDownload(r)}
              >
                <Download aria-hidden="true" />
                {t("cleanup.report")}
              </Button>
            </div>
          );
        },
      },
    ],
    [t, locale, downloading, startDownload],
  );

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (all.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <Play aria-hidden="true" />
          </EmptyMedia>
          <EmptyTitle>{t("cleanup.runs.empty")}</EmptyTitle>
          <EmptyDescription>{t("cleanup.runs.empty.hint")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  else if (runs.length === 0) body = <p className="p-6 text-sm text-muted-foreground">{t("cleanup.noMatch")}</p>;
  else body = <DataTable columns={columns} data={runs} getRowId={(r) => r.runId} />;

  return (
    <div className="flex flex-col gap-4">
      {all.length > 0 ? (
        <Field className="w-64">
          <FieldLabel htmlFor={`${id}-policy`}>{t("cleanup.col.policy")}</FieldLabel>
          <NativeSelect id={`${id}-policy`} value={policy} onChange={(e) => setPolicy(e.target.value)}>
            <NativeSelectOption value="">{t("cleanup.policy.all")}</NativeSelectOption>
            {policyKeys.map((k) => (
              <NativeSelectOption key={k} value={k}>
                {k}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </Field>
      ) : null}
      {downloadError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{downloadError}</AlertDescription>
        </Alert>
      ) : null}
      {body}
      {summaryOf ? <SummaryDialog run={summaryOf} onClose={() => setSummaryOf(undefined)} /> : null}
    </div>
  );
}

function SummaryDialog({ run, onClose }: { run: CleanupRun; onClose: () => void }) {
  const { t, locale } = useI18n();
  const summary = useQuery({ queryKey: [...cleanupKeys.runs, "summary", run.runId], queryFn: ({ signal }) => cleanup.summary(run.runId, signal) });
  const lines = summary.data?.reports ?? [];
  const columns = useMemo<ColumnDef<CleanupReportLine, unknown>[]>(
    () => [
      { id: "name", accessorFn: (l) => l.name ?? "", header: t("cleanup.summary.name") },
      { id: "type", accessorFn: (l) => l.type ?? "", header: t("cleanup.summary.type") },
      { id: "items", accessorFn: (l) => l.items ?? 0, header: t("cleanup.col.items"), meta: { align: "right" }, cell: ({ row }) => (row.original.items ?? 0).toLocaleString(locale) },
      { id: "size", accessorFn: (l) => l.sizeBytes ?? 0, header: t("cleanup.col.size"), meta: { align: "right" }, cell: ({ row }) => formatBytes(row.original.sizeBytes ?? 0) },
    ],
    [t, locale],
  );
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t("cleanup.summary.title", { key: run.policyKey ?? run.runId })}</DialogTitle>
          <DialogDescription>{t(run.dryRun ? "cleanup.summary.dry" : "cleanup.summary.real", { date: formatDate(run.startTime, locale) })}</DialogDescription>
        </DialogHeader>
        {summary.isPending ? (
          <Loading />
        ) : summary.isError ? (
          <ErrorState error={summary.error} onRetry={() => void summary.refetch()} />
        ) : lines.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("cleanup.summary.empty")}</p>
        ) : (
          <DataTable columns={columns} data={lines} getRowId={(l, i) => `${l.name ?? ""}:${i}`} />
        )}
      </DialogContent>
    </Dialog>
  );
}
