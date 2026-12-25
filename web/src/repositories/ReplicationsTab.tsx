/**
 * Replications tab of the repository editor (task 3.7).
 *
 * - Local repositories push to targets: a shared schedule (cron with a
 *   readable hint, event replication) saved for every target at once
 *   (`POST …/replications/multiple/{key}`), and a table of targets (URL,
 *   user, path prefix, what is synced, enabled, last run) with Add, Edit and
 *   Remove (`PUT`/`POST`/`DELETE …/replications/{key}`).
 * - Remote repositories pull from their upstream: one replication with its own
 *   schedule, set up, edited and removed the same way.
 * - Run now (`POST …/replication/execute/{key}`) and the last run per target
 *   (`GET …/replication/{key}`); a notice when this site blocks replications
 *   (`GET …/system/replications`).
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { CalendarClock, Pencil, Play, Plus, Repeat, Trash2 } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { DataTable } from "@indentia/ui/ops/data";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { StatusBadge } from "@indentia/ui/ops/kpi";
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
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { artifactory, queries, type ReplicationConfig, type RepositoryConfig } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { SwitchField, TextField } from "./fields";
import {
  cronProblem,
  DEFAULT_CRON,
  describeCron,
  directionOf,
  replicationBody,
  statusFor,
  statusTone,
  targetUrlProblem,
  timeoutProblem,
  withReplicationDefaults,
  type Direction,
} from "./replicationModel";

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Readable form of a cron expression ("Every day at 02:00"). */
export function cronReading(t: ReturnType<typeof useI18n>["t"], expr: string | undefined): string {
  if (!expr) return "—";
  const d = describeCron(expr);
  return t(d.key, d.vars);
}

/** Last-run state as a badge. */
export function ReplicationStatusBadge({ status }: { status: string | undefined }) {
  const { t } = useI18n();
  const known = ["ok", "inprogress", "incomplete", "failure", "never_run"].includes(status ?? "never_run");
  return (
    <StatusBadge variant={statusTone(status)}>
      {known ? t(`repl.status.${status ?? "never_run"}` as MessageKey) : status}
    </StatusBadge>
  );
}

/** Cron expression input with its readable reading (or the problem) below. */
/** Quartz cron input with its readable reading; shared with the Maven indexer schedule (task 3.8). */
export function CronField({
  id,
  value,
  onChange,
  touched,
  label,
  disabled,
}: {
  id: string;
  value: string;
  onChange: (v: string) => void;
  touched?: boolean;
  label?: string;
  disabled?: boolean;
}) {
  const { t } = useI18n();
  const problem = cronProblem(value);
  const show = problem && (touched || value !== "");
  return (
    <Field data-invalid={Boolean(show)}>
      <FieldLabel htmlFor={id}>{label ?? t("repl.field.cron")}</FieldLabel>
      <Input
        id={id}
        value={value}
        disabled={disabled}
        autoComplete="off"
        spellCheck={false}
        className="font-mono"
        aria-invalid={show ? true : undefined}
        aria-describedby={`${id}-reading ${id}-help`}
        onChange={(e) => onChange(e.target.value)}
      />
      {show ? (
        <FieldError id={`${id}-reading`}>{t(problem === "required" ? "repl.cron.required" : "repl.cron.invalid")}</FieldError>
      ) : (
        <p id={`${id}-reading`} aria-live="polite" className="text-sm font-medium">
          {cronReading(t, value)}
        </p>
      )}
      <FieldDescription id={`${id}-help`}>{t("repl.field.cron.hint")}</FieldDescription>
    </Field>
  );
}

function localTarget(url?: string) {
  try {
    const u = new URL(url ?? "");
    return u.origin === window.location.origin && /^\/artifactory\/[^/]+/.test(u.pathname);
  } catch {
    return false;
  }
}

function Synced({ r, direction }: { r: ReplicationConfig; direction: Direction }) {
  const { t } = useI18n();
  const on = direction === "push" && localTarget(r.url) ? [
    r.syncDeletes ? t("repl.sync.deletes") : null,
    r.syncProperties ? t("repl.sync.properties") : null,
  ].filter(Boolean) : [];
  if (on.length === 0) return <span className="text-muted-foreground">{t("repl.sync.artifactsOnly")}</span>;
  return (
    <div className="flex flex-wrap gap-1">
      {on.map((x) => (
        <Badge key={x} variant="outline">
          {x}
        </Badge>
      ))}
    </div>
  );
}

type Row = { config: ReplicationConfig; last: { status?: string; lastCompleted?: string } };
type T = ReturnType<typeof useI18n>["t"];

function replicationColumns(
  t: T,
  locale: string,
  direction: Direction,
  repoKey: string,
  onEdit: (r: ReplicationConfig) => void,
  onRemove: (r: ReplicationConfig) => void,
): ColumnDef<Row, unknown>[] {
  const reading = (expr: string | undefined) => cronReading(t, expr);
  const where: ColumnDef<Row, unknown>[] =
    direction === "push"
      ? [
          {
            id: "url",
            accessorFn: (r) => r.config.url ?? "",
            header: t("repl.col.target"),
            cell: ({ row }) => <span className="font-mono text-xs break-all">{row.original.config.url}</span>,
          },
          { id: "username", accessorFn: (r) => r.config.username || "—", header: t("repl.col.username") },
        ]
      : [
          {
            id: "schedule",
            accessorFn: (r) => r.config.cronExp ?? "",
            header: t("repl.col.schedule"),
            cell: ({ row }) => (
              <div className="flex flex-col">
                <span>{reading(row.original.config.cronExp)}</span>
                <span className="font-mono text-xs text-muted-foreground">{row.original.config.cronExp}</span>
              </div>
            ),
          },
        ];
  return [
    ...where,
    { id: "prefix", accessorFn: (r) => r.config.pathPrefix || "—", header: t("repl.col.pathPrefix") },
    { id: "synced", header: t("repl.col.synced"), enableSorting: false, cell: ({ row }) => <Synced r={row.original.config} direction={direction} /> },
    {
      id: "enabled",
      accessorFn: (r) => (r.config.enabled === false ? 0 : 1),
      header: t("repl.col.enabled"),
      cell: ({ row }) => (
        <StatusBadge variant={row.original.config.enabled === false ? "neutral" : "success"}>
          {t(row.original.config.enabled === false ? "repl.disabled" : "repl.enabled")}
        </StatusBadge>
      ),
    },
    {
      id: "last",
      accessorFn: (r) => r.last.status ?? "",
      header: t("repl.col.lastRun"),
      cell: ({ row }) => (
        <div className="flex flex-col items-start gap-0.5">
          <ReplicationStatusBadge status={row.original.last.status} />
          {row.original.last.lastCompleted ? (
            <span className="text-xs text-muted-foreground">{formatDate(row.original.last.lastCompleted, locale)}</span>
          ) : null}
        </div>
      ),
    },
    {
      id: "actions",
      header: t("repl.col.actions"),
      enableSorting: false,
      meta: { align: "right" },
      cell: ({ row }) => {
        const name = row.original.config.url || repoKey;
        return (
          <div className="flex justify-end gap-1">
            <Button type="button" variant="ghost" size="sm" aria-label={t("repl.edit.label", { name })} onClick={() => onEdit(row.original.config)}>
              <Pencil aria-hidden="true" />
              {t("repl.edit")}
            </Button>
            <Button type="button" variant="ghost" size="sm" aria-label={t("repl.remove.label", { name })} onClick={() => onRemove(row.original.config)}>
              <Trash2 aria-hidden="true" />
              {t("repl.remove")}
            </Button>
          </div>
        );
      },
    },
  ];
}

export function ReplicationsTab({ config }: { config: RepositoryConfig }) {
  const { t, locale } = useI18n();
  const client = useQueryClient();
  const direction = directionOf(config.rclass) ?? "push";
  const list = useQuery(queries.replications(config.key));
  const has = (list.data?.length ?? 0) > 0;
  const status = useQuery({ ...queries.replicationStatus(config.key), enabled: has });
  const block = useQuery(queries.replicationBlock());
  const [editing, setEditing] = useState<ReplicationConfig | "new">();
  const [removing, setRemoving] = useState<ReplicationConfig>();
  const [done, setDone] = useState("");

  const refresh = async () => {
    await Promise.all([
      client.invalidateQueries({ queryKey: queries.keys.replication }),
      // The repository list and the Multi-site tab count replications too.
      client.invalidateQueries({ queryKey: ["repositories"] }),
    ]);
  };
  const run = useMutation({
    mutationFn: () => artifactory.runReplication(config.key),
    onMutate: () => setDone(""),
    onSuccess: async () => {
      setDone(t("repl.run.done", { key: config.key }));
      await client.invalidateQueries({ queryKey: queries.keys.replicationStatus(config.key) });
    },
  });
  const remove = useMutation({
    mutationFn: (r: ReplicationConfig) => artifactory.deleteReplication(config.key, direction === "push" ? r.url : undefined),
    onMutate: () => setDone(""),
    onSuccess: async (_r, rep) => {
      setDone(direction === "push" ? t("repl.removed.push", { url: rep.url ?? "" }) : t("repl.removed.pull", { key: config.key }));
      await refresh();
    },
  });
  const failure = [run, remove].find((m) => m.isError);

  const rows = useMemo(() => (list.data ?? []).map((r) => withReplicationDefaults(r, direction)), [list.data, direction]);
  // The last run is part of the row data, so the cells (and the focus in them) survive a status refresh.
  const tableRows: Row[] = useMemo(
    () => rows.map((config) => ({ config, last: statusFor(status.data, direction === "push" ? config.url : undefined) })),
    [rows, status.data, direction],
  );
  const columns = useMemo(() => replicationColumns(t, locale, direction, config.key, setEditing, setRemoving), [t, locale, direction, config.key]);

  if (list.isPending) return <Loading />;
  if (list.isError) return <ErrorState error={list.error} onRetry={() => void list.refetch()} />;

  const blocked = direction === "push" ? block.data?.blockPushReplications : block.data?.blockPullReplications;
  const sharedCron = rows.find((r) => r.cronExp)?.cronExp ?? DEFAULT_CRON;
  const sharedEvents = Boolean(rows[0]?.enableEventReplication);

  const actions = (
    <div className="flex flex-wrap gap-2">
      <Button type="button" variant="outline" size="sm" disabled={!has || run.isPending} onClick={() => run.mutate()}>
        <Play aria-hidden="true" />
        {t("repl.run")}
      </Button>
      {direction === "push" || !has ? (
        <Button type="button" size="sm" onClick={() => setEditing("new")}>
          <Plus aria-hidden="true" />
          {t(direction === "push" ? "repl.add.push" : "repl.add.pull")}
        </Button>
      ) : null}
    </div>
  );

  return (
    <div className="flex flex-col gap-4">
      {blocked ? (
        <Alert role="note">
          <AlertTitle>{t(direction === "push" ? "repl.blocked.push" : "repl.blocked.pull")}</AlertTitle>
          <AlertDescription>{t("repl.blocked.hint")}</AlertDescription>
        </Alert>
      ) : null}
      {direction === "push" && has ? <ScheduleCard repoKey={config.key} rows={rows} cron={sharedCron} events={sharedEvents} onSaved={refresh} /> : null}
      <FormSectionCard
        icon={Repeat}
        title={t(direction === "push" ? "repl.targets" : "repl.pull")}
        description={direction === "push" ? t("repl.targets.hint") : t("repl.pull.hint", { url: String(config.url ?? "") })}
        learnMore={actions}
      >
        <div className="flex flex-col gap-3">
          <p role="status" className="text-sm text-muted-foreground empty:hidden">
            {run.isPending ? t("repl.run.pending") : remove.isPending ? t("repl.removing") : done}
          </p>
          {failure ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(failure.error)}</AlertDescription>
            </Alert>
          ) : null}
          {status.isError ? <ErrorState error={status.error} onRetry={() => void status.refetch()} /> : null}
          {has ? (
            <DataTable
              columns={columns}
              data={tableRows}
              getRowId={(r) => r.config.url || config.key}
              emptyLabel={t("repl.empty.push")}
              density="compact"
            />
          ) : (
            <Empty className="border">
              <EmptyHeader>
                <EmptyTitle>{t(direction === "push" ? "repl.empty.push" : "repl.empty.pull")}</EmptyTitle>
                <EmptyDescription>{t(direction === "push" ? "repl.empty.push.hint" : "repl.empty.pull.hint")}</EmptyDescription>
              </EmptyHeader>
              <EmptyContent>
                <Button type="button" onClick={() => setEditing("new")}>
                  <Plus aria-hidden="true" />
                  {t(direction === "push" ? "repl.add.push" : "repl.add.pull")}
                </Button>
              </EmptyContent>
            </Empty>
          )}
        </div>
      </FormSectionCard>
      {editing ? (
        <ReplicationDialog
          repoKey={config.key}
          localPull={localTarget(config.url)}
          direction={direction}
          initial={editing === "new" ? undefined : editing}
          others={rows.map((r) => r.url ?? "").filter((u) => editing === "new" || u !== editing.url)}
          shared={{ cronExp: sharedCron, enableEventReplication: sharedEvents }}
          onDone={async (msg) => {
            setDone(msg);
            await refresh();
          }}
          onClose={() => setEditing(undefined)}
        />
      ) : null}
      <AlertDialog open={removing !== undefined} onOpenChange={(o) => !o && setRemoving(undefined)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t(direction === "push" ? "repl.remove.push.title" : "repl.remove.pull.title")}</AlertDialogTitle>
            <AlertDialogDescription>
              {direction === "push"
                ? t("repl.remove.push.description", { url: removing?.url ?? "", key: config.key })
                : t("repl.remove.pull.description", { key: config.key })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={() => removing && !remove.isPending && remove.mutate(removing)}>
              {t("repl.remove")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

/** Local: the schedule shared by every push target, saved for all of them at once. */
function ScheduleCard({
  repoKey,
  rows,
  cron: savedCron,
  events: savedEvents,
  onSaved,
}: {
  repoKey: string;
  rows: ReplicationConfig[];
  cron: string;
  events: boolean;
  onSaved: () => Promise<void>;
}) {
  const { t } = useI18n();
  const id = useId();
  const [cron, setCron] = useState(savedCron);
  const [events, setEvents] = useState(savedEvents);
  const [saved, setSaved] = useState("");
  const dirty = cron.trim() !== savedCron || events !== savedEvents;
  const invalid = Boolean(cronProblem(cron));
  const save = useMutation({
    mutationFn: () =>
      artifactory.updateReplications(repoKey, {
        cronExp: cron.trim(),
        enableEventReplication: events,
        replications: rows.map((r) => replicationBody({ ...r, cronExp: cron.trim(), enableEventReplication: events, syncStatistics: false, ...(localTarget(r.url) ? {} : {syncDeletes:false, syncProperties:false}) }, repoKey)),
      }),
    onMutate: () => setSaved(""),
    onSuccess: async () => {
      setSaved(t("repl.schedule.saved", { key: repoKey }));
      await onSaved();
    },
  });
  return (
    <FormSectionCard icon={CalendarClock} title={t("repl.schedule")} description={t("repl.schedule.hint")}>
      <div className="flex flex-col gap-3">
        <div className="max-w-md">
          <CronField id={`${id}-cron`} value={cron} onChange={setCron} />
        </div>
        <SwitchField
          id={`${id}-events`}
          label={t("repl.field.events")}
          hint={t("repl.field.events.hint")}
          checked={events}
          onChange={setEvents}
        />
        <div className="flex flex-wrap items-center gap-3">
          <Button type="button" disabled={!dirty || invalid || save.isPending} onClick={() => save.mutate()}>
            {save.isPending ? t("repoEdit.saving") : t("repl.schedule.save")}
          </Button>
          {dirty ? (
            <Button
              type="button"
              variant="ghost"
              onClick={() => {
                setCron(savedCron);
                setEvents(savedEvents);
              }}
            >
              {t("repoEdit.reset")}
            </Button>
          ) : null}
          <span role="status" className="text-sm text-muted-foreground">
            {saved}
          </span>
        </div>
        {save.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{message(save.error)}</AlertDescription>
          </Alert>
        ) : null}
      </div>
    </FormSectionCard>
  );
}

const URL_PROBLEMS = { required: "repl.url.required", invalid: "repl.url.invalid", duplicate: "repl.url.duplicate" } as const;

/** Add or edit a push target (local) or the pull replication (remote). */
function ReplicationDialog({
  localPull,
  repoKey,
  direction,
  initial,
  others,
  shared,
  onDone,
  onClose,
}: {
  repoKey: string;
  direction: Direction;
  localPull: boolean;
  initial?: ReplicationConfig;
  others: string[];
  shared: { cronExp: string; enableEventReplication: boolean };
  onDone: (message: string) => Promise<void>;
  onClose: () => void;
}) {
  const { t, locale } = useI18n();
  const id = useId();
  const editing = initial !== undefined;
  const [draft, setDraft] = useState<ReplicationConfig>(() =>
    withReplicationDefaults(initial ?? (direction === "push" ? { ...shared } : {}), direction),
  );
  const [timeout, setTimeoutText] = useState(String(draft.socketTimeoutMillis ?? ""));
  const [touched, setTouched] = useState(false);
  const set = (p: Partial<ReplicationConfig>) => setDraft((d) => ({ ...d, ...p }));
  const push = direction === "push";
  const localPush = push && localTarget(draft.url?.trim());
  const urlProblem = push && !editing ? targetUrlProblem(String(draft.url ?? ""), others) : undefined;
  const cronBad = !push && Boolean(cronProblem(String(draft.cronExp ?? "")));
  const timeoutBad = push && timeoutProblem(timeout);
  const invalid = Boolean(urlProblem) || cronBad || timeoutBad;

  const save = useMutation({
    mutationFn: () => {
      const body = replicationBody(
        { ...draft, url: push ? String(draft.url ?? "").trim() : undefined, ...(push ? { socketTimeoutMillis: Number(timeout) } : { cronExp: String(draft.cronExp).trim() }) },
        repoKey,
      );
      if (!push) delete body.url;
      if (!localPush) { body.syncDeletes = false; body.syncProperties = false; }
      if (!push && !localPull) body.enableEventReplication = false;
      if (push) body.syncStatistics = false;
      return editing ? artifactory.updateReplication(repoKey, body) : artifactory.createReplication(repoKey, body);
    },
    onSuccess: async () => {
      const url = String(draft.url ?? "").trim();
      await onDone(
        push
          ? t(editing ? "repl.saved.push" : "repl.added.push", { url })
          : t(editing ? "repl.saved.pull" : "repl.added.pull", { key: repoKey }),
      );
      onClose();
    },
  });

  const title = push ? (editing ? "repl.dialog.editPush" : "repl.dialog.addPush") : editing ? "repl.dialog.editPull" : "repl.dialog.addPull";
  const showUrl = urlProblem && (touched || urlProblem === "duplicate" || String(draft.url ?? "") !== "");

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-xl">
        <form
          noValidate
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            // The dialog sits inside the repository editor's form (through the portal's React tree).
            e.preventDefault();
            e.stopPropagation();
            setTouched(true);
            if (!invalid && !save.isPending) save.mutate();
          }}
        >
          <DialogHeader>
            <DialogTitle>{t(title)}</DialogTitle>
            <DialogDescription>{t(push ? "repl.dialog.push.description" : "repl.dialog.pull.description", { key: repoKey })}</DialogDescription>
          </DialogHeader>
          {push ? (
            <div className="grid gap-4 sm:grid-cols-2">
              <div className="sm:col-span-2">
                <Field data-invalid={Boolean(showUrl)}>
                  <FieldLabel htmlFor={`${id}-url`}>{t("repl.field.url")}</FieldLabel>
                  <Input
                    id={`${id}-url`}
                    type="url"
                    value={String(draft.url ?? "")}
                    readOnly={editing}
                    autoComplete="off"
                    spellCheck={false}
                    placeholder="https://site.example/artifactory/repo-key"
                    aria-invalid={showUrl ? true : undefined}
                    aria-describedby={showUrl ? `${id}-url-err` : `${id}-url-hint`}
                    onChange={(e) => set({ url: e.target.value })}
                  />
                  {showUrl && urlProblem ? (
                    <FieldError id={`${id}-url-err`}>{t(URL_PROBLEMS[urlProblem])}</FieldError>
                  ) : (
                    <FieldDescription id={`${id}-url-hint`}>{t(editing ? "repl.field.url.fixed" : "repl.field.url.hint")}</FieldDescription>
                  )}
                </Field>
              </div>
              <TextField id={`${id}-user`} label={t("repl.field.username")} value={String(draft.username ?? "")} onChange={(v) => set({ username: v })} autoComplete="off" />
              <TextField
                id={`${id}-pass`}
                label={t("repl.field.password")}
                value={String(draft.password ?? "")}
                onChange={(v) => set({ password: v })}
                type="password"
                autoComplete="new-password"
                hint={editing ? t("repoEdit.field.password.keep") : undefined}
              />
              <TextField
                id={`${id}-timeout`}
                label={t("repl.field.timeout")}
                value={timeout}
                onChange={setTimeoutText}
                error={timeoutBad ? t("repl.field.timeout.invalid") : undefined}
              />
              <TextField
                id={`${id}-prefix`}
                label={t("repl.field.pathPrefix")}
                value={String(draft.pathPrefix ?? "")}
                onChange={(v) => set({ pathPrefix: v })}
                hint={t("repl.field.pathPrefix.hint")}
              />
            </div>
          ) : (
            <div className="grid gap-4 sm:grid-cols-2">
              <div className="sm:col-span-2">
                <CronField id={`${id}-cron`} value={String(draft.cronExp ?? "")} onChange={(v) => set({ cronExp: v })} touched={touched} />
              </div>
              <TextField
                id={`${id}-prefix`}
                label={t("repl.field.pathPrefix")}
                value={String(draft.pathPrefix ?? "")}
                onChange={(v) => set({ pathPrefix: v })}
                hint={t("repl.field.pathPrefix.hint")}
              />
            </div>
          )}
          <div className="flex flex-col gap-1">
            <SwitchField id={`${id}-enabled`} label={t("repl.field.enabled")} checked={draft.enabled !== false} onChange={(v) => set({ enabled: v })} />
            {localPush && <>
            <SwitchField
              id={`${id}-deletes`}
              label={t("repl.field.syncDeletes")}
              hint={t("repl.field.syncDeletes.hint")}
              checked={Boolean(draft.syncDeletes)}
              onChange={(v) => set({ syncDeletes: v })}
            />
            <SwitchField id={`${id}-props`} label={t("repl.field.syncProperties")} checked={Boolean(draft.syncProperties)} onChange={(v) => set({ syncProperties: v })} />
            </>}
            {push && !localPush && <p className="text-sm text-muted-foreground">{locale === "nl" ? "Externe bestandsreplicatie kopieert alleen bestanden. Gebruik Overdrachten voor volledige OCI-images." : "External file replication copies files only. Use Transfers for complete OCI images."}</p>}
            {!push && localPull && (
              <SwitchField
                id={`${id}-events`}
                label={t("repl.field.events")}
                hint={t("repl.field.events.pull.hint")}
                checked={Boolean(draft.enableEventReplication)}
                onChange={(v) => set({ enableEventReplication: v })}
              />
            )}
          </div>
          {push && !editing ? <p className="text-xs text-muted-foreground">{t("repl.dialog.sharedSchedule")}</p> : null}
          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(save.error)}</AlertDescription>
            </Alert>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("repoEdit.saving") : t(editing ? "repl.dialog.save" : "repl.dialog.add")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
