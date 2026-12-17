/**
 * `/admin/backups` (task 9.8): the backup definitions of the system
 * configuration (`<backups>`): key, schedule, folder on the server,
 * retention, archive, repositories and builds. A dialog creates or edits one
 * (one merge patch `backups: {<key>: {...}}`); delete is confirmed
 * (`backups: {<key>: null}`). **Run now** runs a full system export into the
 * backup's folder (`POST /artifactory/api/export/system`); the public API has
 * no call that runs a stored backup definition with its repository selection.
 */
import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Pencil, Play, Plus, Trash2 } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { DataTable, FilterBar } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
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
import { Button } from "@indentia/ui/primitives/button";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { useSearchParams } from "react-router";
import { maintenance, queries, type Page, type RepositorySummary } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { ServerLog } from "../importexport/ImportExportPage";
import { useSystemTransfer } from "../importexport/SystemTransferPage";
import { SwitchField, TextField } from "../repositories/fields";
import { describeCron } from "../repositories/replicationModel";
import { NAME_PROBLEM_KEYS } from "../settings/configModel";
import { message, StatusLine } from "../settings/shared";
import { UnreadableConfig, useConfigPatch } from "../settings/useConfig";
import {
  BACKUP_PROBLEM_KEYS,
  backupDraft,
  backupInvalid,
  backupPatch,
  backupProblems,
  readBackups,
  removeBackupPatch,
  type Backup,
  type BackupDraft,
  type BackupProblems,
} from "./model";

/** Repositories a backup can hold: everything with its own storage or cache. */
const backupRepos = (list: RepositorySummary[] | undefined) =>
  (list ?? []).filter((r) => r.type.toUpperCase() !== "VIRTUAL").sort((a, b) => a.key.localeCompare(b.key));

export function BackupsPage() {
  const { t } = useI18n();
  const config = useQuery({
    ...queries.systemConfiguration(),
    // The page edits these values: always read the current ones when it opens.
    staleTime: 0,
    select: (xml: string): Backup[] => {
      const b = readBackups(xml);
      if (!b) throw new UnreadableConfig(t("settings.unreadable"));
      return b;
    },
  });
  const repos = useQuery(queries.repositories({}));
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const [editing, setEditing] = useState<{ stored?: Backup }>();
  const [removing, setRemoving] = useState<string>();
  const [running, setRunning] = useState<Backup>();
  const [done, setDone] = useState("");
  const remove = useConfigPatch(
    (key: string) => removeBackupPatch(key),
    (key) => {
      setDone(t("backups.removed", { key }));
      setRemoving(undefined);
    },
  );
  const run = useSystemTransfer(maintenance.exportSystem);

  const backups = useMemo(() => config.data ?? [], [config.data]);
  const shown = backups.filter((b) => !q || [b.key, b.dir].some((s) => s.toLowerCase().includes(q.toLowerCase()))).sort((a, b) => a.key.localeCompare(b.key));

  const { reset: resetRemove } = remove;
  const { reset: resetRun } = run;
  const columns = useMemo<ColumnDef<Backup, unknown>[]>(
    () => [
      {
        id: "key",
        accessorKey: "key",
        header: t("backups.col.key"),
        cell: ({ row }) => <span className="font-medium">{row.original.key}</span>,
      },
      {
        id: "enabled",
        accessorFn: (b) => b.enabled,
        header: t("backups.col.status"),
        cell: ({ row }) =>
          row.original.enabled ? (
            <StatusBadge variant="success">{t("backups.enabled")}</StatusBadge>
          ) : (
            <StatusBadge variant="neutral">{t("backups.disabled")}</StatusBadge>
          ),
      },
      {
        id: "schedule",
        accessorKey: "cronExp",
        header: t("backups.col.schedule"),
        cell: ({ row }) => {
          const r = describeCron(row.original.cronExp);
          return (
            <span className="flex flex-col">
              <span className="text-sm">{t(r.key, r.vars)}</span>
              <code className="text-xs text-muted-foreground">{row.original.cronExp}</code>
            </span>
          );
        },
      },
      {
        id: "dir",
        accessorKey: "dir",
        header: t("backups.col.dir"),
        cell: ({ row }) => <code className="text-sm">{row.original.dir}</code>,
      },
      {
        id: "retention",
        accessorKey: "retentionPeriodHours",
        header: t("backups.col.retention"),
        cell: ({ row }) => {
          const b = row.original;
          const kept = b.retentionPeriodHours === 0 ? t("backups.incremental") : t("backups.hours", { count: b.retentionPeriodHours });
          return <span className="text-sm">{b.createArchive ? `${kept} · ${t("backups.archive")}` : kept}</span>;
        },
      },
      {
        id: "content",
        header: t("backups.col.content"),
        enableSorting: false,
        cell: ({ row }) => {
          const b = row.original;
          const reposText =
            b.excludedRepositories.length === 0 && !b.excludeNewRepositories
              ? t("backups.repos.all")
              : t("backups.repos.excluded", {
                  count: b.excludedRepositories.length,
                });
          return (
            <span className="text-sm">
              {reposText} · {b.excludeBuilds ? t("backups.builds.excluded") : t("backups.builds.included")}
            </span>
          );
        },
      },
      {
        id: "actions",
        header: t("backups.col.actions"),
        enableSorting: false,
        meta: { align: "right" },
        cell: ({ row }) => (
          <div className="flex justify-end gap-1">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              aria-label={t("backups.run.label", { key: row.original.key })}
              onClick={() => {
                resetRun();
                setRunning(row.original);
              }}
            >
              <Play aria-hidden="true" />
              {t("backups.run")}
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              aria-label={t("backups.edit.label", { key: row.original.key })}
              onClick={() => setEditing({ stored: row.original })}
            >
              <Pencil aria-hidden="true" />
              {t("backups.edit")}
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              aria-label={t("backups.remove.label", { key: row.original.key })}
              onClick={() => {
                resetRemove();
                setRemoving(row.original.key);
              }}
            >
              <Trash2 aria-hidden="true" />
              {t("backups.remove")}
            </Button>
          </div>
        ),
      },
    ],
    [t, resetRemove, resetRun, setEditing, setRemoving, setRunning],
  );

  const newButton = (
    <Button type="button" onClick={() => setEditing({})}>
      <Plus aria-hidden="true" />
      {t("backups.new")}
    </Button>
  );

  let body;
  if (config.isPending) body = <Loading />;
  else if (config.isError) body = <ErrorState error={config.error} onRetry={() => void config.refetch()} />;
  else if (backups.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("backups.empty")}</EmptyTitle>
          <EmptyDescription>{t("backups.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{newButton}</EmptyContent>
      </Empty>
    );
  else
    body = (
      <>
        <FilterBar
          searchValue={q}
          onSearchChange={(s) =>
            setParams(
              (prev) => {
                const p = new URLSearchParams(prev);
                if (s) p.set("q", s);
                else p.delete("q");
                return p;
              },
              { replace: true },
            )
          }
          searchPlaceholder={t("backups.filter")}
          viewToggle={
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {t("settings.count", {
                shown: shown.length,
                total: backups.length,
              })}
            </span>
          }
        />
        <DataTable columns={columns} data={shown} getRowId={(b) => b.key} emptyLabel={t("settings.noMatch")} />
      </>
    );

  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("backups.title")} description={t("backups.description")} actions={config.isSuccess ? newButton : null} />
      <StatusLine
        text={
          run.isPending
            ? t("backups.run.pending", {
                path: run.variables?.exportPath ?? "",
              })
            : run.isSuccess
              ? t("backups.run.done", { path: run.variables.exportPath })
              : done
        }
      />
      {run.isError && !running ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(run.error)}</AlertDescription>
        </Alert>
      ) : null}
      {run.isSuccess ? <ServerLog text={run.data} /> : null}
      {body}
      {editing ? (
        <BackupDialog
          stored={editing.stored}
          all={backups}
          repos={repos}
          onSaved={(key) => {
            setDone(t(editing.stored ? "backups.saved" : "backups.created", { key }));
            setEditing(undefined);
          }}
          onClose={() => setEditing(undefined)}
        />
      ) : null}
      <AlertDialog open={removing !== undefined} onOpenChange={(o) => !o && setRemoving(undefined)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("backups.remove.title", { key: removing ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("backups.remove.description")}</AlertDialogDescription>
          </AlertDialogHeader>
          {remove.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(remove.error)}</AlertDescription>
            </Alert>
          ) : null}
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={remove.isPending}
              onClick={(e) => {
                e.preventDefault();
                if (removing && !remove.isPending) remove.mutate(removing);
              }}
            >
              {t("backups.remove")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      <AlertDialog open={running !== undefined} onOpenChange={(o) => !o && setRunning(undefined)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("backups.run.title", { key: running?.key ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("backups.run.description", { path: running?.dir ?? "" })}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                if (!running) return;
                setDone("");
                run.mutate({
                  exportPath: running.dir,
                  includeMetadata: true,
                  createArchive: running.createArchive,
                  excludeContent: false,
                  verbose: false,
                  failOnError: true,
                  failIfEmpty: false,
                  m2: false,
                  bypassFiltering: false,
                });
                setRunning(undefined);
              }}
            >
              {t("backups.run")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

function BackupDialog({
  stored,
  all,
  repos,
  onSaved,
  onClose,
}: {
  stored?: Backup;
  all: Backup[];
  repos: UseQueryResult<Page<RepositorySummary>>;
  onSaved: (key: string) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const list = backupRepos(repos.data?.items);
  const keys = list.map((r) => r.key);
  const [draft, setDraft] = useState<BackupDraft>(() => backupDraft(stored, keys));
  // The repository list may arrive after the dialog opened: start the selection again from the stored exclusions.
  const [seeded, setSeeded] = useState(repos.isSuccess);
  if (!seeded && repos.isSuccess) {
    setSeeded(true);
    if (stored) setDraft((d) => ({ ...d, included: backupDraft(stored, keys).included }));
  }
  const [tried, setTried] = useState(false);
  const set = (patch: Partial<BackupDraft>) => setDraft((d) => ({ ...d, ...patch }));
  const problems = backupProblems(
    draft,
    all.map((b) => b.key).filter((k) => k !== stored?.key),
  );
  const save = useConfigPatch(
    (d: BackupDraft) => backupPatch(d, keys),
    (d) => onSaved(d.key.trim()),
  );
  // A selection needs the repository list; "every repository" does not.
  const needsRepos = !draft.allRepositories && !repos.isSuccess;

  const err = (f: keyof BackupProblems): string | undefined => {
    const p = problems[f];
    if (!p) return undefined;
    if ((p === "required" || p === "none") && !tried) return undefined;
    if (f === "key") return t(NAME_PROBLEM_KEYS[p as keyof typeof NAME_PROBLEM_KEYS]);
    return t((BACKUP_PROBLEM_KEYS[f] as Record<string, Parameters<typeof t>[0]>)[p]);
  };
  const cron = describeCron(draft.cronExp);
  const toggle = (key: string, on: boolean) =>
    set({
      included: on ? [...draft.included, key] : draft.included.filter((k) => k !== key),
    });

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
        <form
          noValidate
          aria-label={t("backups.form")}
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            setTried(true);
            if (!backupInvalid(problems) && !needsRepos && !save.isPending) save.mutate(draft);
          }}
        >
          <DialogHeader>
            <DialogTitle>{stored ? t("backups.dialog.edit", { key: stored.key }) : t("backups.dialog.new")}</DialogTitle>
            <DialogDescription>{t("backups.dialog.description")}</DialogDescription>
          </DialogHeader>
          <TextField
            id={`${id}-key`}
            label={t("backups.field.key")}
            value={draft.key}
            onChange={(key) => set({ key })}
            readOnly={Boolean(stored)}
            hint={t(stored ? "backups.field.key.locked" : "settings.name.hint")}
            error={stored ? undefined : err("key")}
            autoComplete="off"
          />
          <SwitchField
            id={`${id}-enabled`}
            label={t("backups.field.enabled")}
            hint={t("backups.field.enabled.hint")}
            checked={draft.enabled}
            onChange={(enabled) => set({ enabled })}
          />
          <TextField
            id={`${id}-cron`}
            label={t("maint.cron")}
            value={draft.cronExp}
            onChange={(cronExp) => set({ cronExp })}
            hint={t(cron.key, cron.vars)}
            error={err("cronExp")}
            autoComplete="off"
          />
          <TextField
            id={`${id}-dir`}
            label={t("backups.field.dir")}
            value={draft.dir}
            onChange={(dir) => set({ dir })}
            hint={t("backups.field.dir.hint")}
            error={err("dir")}
            autoComplete="off"
          />
          <TextField
            id={`${id}-retention`}
            label={t("backups.field.retention")}
            value={draft.retentionHours}
            inputMode="numeric"
            onChange={(retentionHours) => set({ retentionHours })}
            hint={t("backups.field.retention.hint")}
            error={err("retentionHours")}
          />
          <div className="flex flex-col gap-1">
            <SwitchField
              id={`${id}-archive`}
              label={t("backups.field.archive")}
              hint={t("backups.field.archive.hint")}
              checked={draft.createArchive}
              onChange={(createArchive) => set({ createArchive })}
            />
            <SwitchField
              id={`${id}-builds`}
              label={t("backups.field.excludeBuilds")}
              hint={t("backups.field.excludeBuilds.hint")}
              checked={draft.excludeBuilds}
              onChange={(excludeBuilds) => set({ excludeBuilds })}
            />
            <SwitchField
              id={`${id}-mail`}
              label={t("backups.field.mail")}
              hint={t("backups.field.mail.hint")}
              checked={draft.sendMailOnError}
              onChange={(sendMailOnError) => set({ sendMailOnError })}
            />
          </div>
          <fieldset className="flex flex-col gap-2" aria-describedby={`${id}-repos-hint`}>
            <legend className="mb-1 text-sm font-medium">{t("backups.field.repos")}</legend>
            <SwitchField
              id={`${id}-all`}
              label={t("backups.field.allRepos")}
              hint={t("backups.field.allRepos.hint")}
              checked={draft.allRepositories}
              onChange={(allRepositories) => set({ allRepositories })}
            />
            {draft.allRepositories ? null : repos.isPending ? (
              <Loading />
            ) : repos.isError ? (
              <ErrorState error={repos.error} onRetry={() => void repos.refetch()} />
            ) : list.length === 0 ? (
              <p className="text-sm text-muted-foreground">{t("backups.field.repos.none")}</p>
            ) : (
              <ul className="grid max-h-56 gap-2 overflow-y-auto sm:grid-cols-2">
                {list.map((r) => (
                  <li key={r.key}>
                    <label className="flex items-center gap-2 text-sm">
                      <Checkbox checked={draft.included.includes(r.key)} onCheckedChange={(c) => toggle(r.key, c === true)} />
                      <span className="font-medium">{r.key}</span>
                      <span className="text-xs text-muted-foreground">{`${r.packageType} · ${r.type.toLowerCase()}`}</span>
                    </label>
                  </li>
                ))}
              </ul>
            )}
            <p id={`${id}-repos-hint`} className="text-xs text-muted-foreground" aria-live="polite">
              {draft.allRepositories
                ? t("backups.field.repos.allHint")
                : t("backups.field.repos.count", {
                    count: draft.included.length,
                  })}
            </p>
            {err("included") ? (
              <p role="alert" className="text-sm text-destructive">
                {err("included")}
              </p>
            ) : null}
          </fieldset>
          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(save.error)}</AlertDescription>
            </Alert>
          ) : null}
          {tried && backupInvalid(problems) ? (
            <p role="alert" className="text-sm text-destructive">
              {t("settings.fixErrors")}
            </p>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending || needsRepos}>
              {save.isPending ? t("settings.saving") : t(stored ? "settings.save" : "backups.create")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
