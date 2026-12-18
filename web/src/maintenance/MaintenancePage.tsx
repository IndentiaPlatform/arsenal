/**
 * `/admin/maintenance` (task 9.8): schedules of garbage collection, of the
 * cleanup of unused cached artifacts and of virtual repository caches, and
 * the storage quota, saved from a dirty-state bar as one merge patch; storage
 * actions run now: garbage collection, storage optimisation and pruning of
 * unreferenced data (with its status); maintenance work running on the server.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Eraser, Gauge, Layers, Recycle, Trash2, Wrench } from "lucide-react";
import { useId, useState } from "react";
import { FormSectionCard } from "@indentia/ui/ops/forms";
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
import { artifactory, maintenance, queries } from "../api";
import { served, servedAll, SYSTEM_CONFIG } from "../api/served";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { TaskList } from "../importexport/TaskList";
import { formatDate } from "../packages/PackagesPage";
import { SwitchField, TextField } from "../repositories/fields";
import { describeCron } from "../repositories/replicationModel";
import { message, SaveBar, StatusLine } from "../settings/shared";
import { UnreadableConfig } from "../settings/useConfig";
import {
  isMaintenanceTask,
  MAINTENANCE_PROBLEM_KEYS,
  maintenanceDraft,
  maintenancePatch,
  maintenanceProblems,
  pruneActive,
  pruneState,
  readMaintenance,
  type MaintenanceDraft,
  type MaintenanceField,
  type MaintenanceSettings,
  type PruneState,
} from "./model";

const MAINTENANCE = ["maintenance"] as const;
const PRUNE_STATUS = ["system", "prune-status"] as const;

const PRUNE_KEYS: Record<PruneState, MessageKey> = {
  idle: "maint.prune.idle",
  running: "maint.prune.running",
  stopping: "maint.prune.stopping",
  finished: "maint.prune.finished",
  stopped: "maint.prune.stopped",
  failed: "maint.prune.failed",
};
const PRUNE_VARIANT: Record<PruneState, "neutral" | "info" | "success" | "warning" | "critical"> = {
  idle: "neutral",
  running: "info",
  stopping: "warning",
  finished: "success",
  stopped: "warning",
  failed: "critical",
};

export function MaintenancePage() {
  const { t } = useI18n();
  // The schedules and quota live in the system configuration; without it only the GC run is offered.
  const configServed = servedAll(...SYSTEM_CONFIG);
  const config = useQuery({
    ...queries.systemConfiguration(),
    enabled: configServed,
    // The page edits these values: always read the current ones when it opens.
    staleTime: 0,
    select: (xml: string): MaintenanceSettings => {
      const m = readMaintenance(xml);
      if (!m) throw new UnreadableConfig(t("settings.unreadable"));
      return m;
    },
  });
  // Kept here: the form remounts after a save, and the result line must survive that.
  const [done, setDone] = useState("");

  let body;
  if (!configServed) body = <GcCard />;
  else if (config.isPending) body = <Loading />;
  else if (config.isError) body = <ErrorState error={config.error} onRetry={() => void config.refetch()} />;
  else body = <MaintenanceForm key={JSON.stringify(config.data)} stored={config.data} done={done} setDone={setDone} />;

  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("maint.title")} description={t("maint.description")} />
      {body}
      <StorageActions />
      <TaskList
        filter={isMaintenanceTask}
        mutationKey={MAINTENANCE}
        title={t("maint.tasks")}
        hint={t("maint.tasks.hint")}
        others={(count) => t("maint.tasks.others", { count })}
        empty={t("maint.tasks.empty")}
      />
    </section>
  );
}

export function CronField({
  id,
  label,
  hint,
  value,
  error,
  onChange,
}: {
  id: string;
  label: string;
  hint: string;
  value: string;
  error?: string;
  onChange: (v: string) => void;
}) {
  const { t } = useI18n();
  const reading = describeCron(value);
  return (
    <TextField id={id} label={label} value={value} autoComplete="off" onChange={onChange} error={error} hint={`${t(reading.key, reading.vars)}. ${hint}`} />
  );
}

function MaintenanceForm({ stored, done, setDone }: { stored: MaintenanceSettings; done: string; setDone: (s: string) => void }) {
  const { t } = useI18n();
  const id = useId();
  const client = useQueryClient();
  const [draft, setDraft] = useState<MaintenanceDraft>(() => maintenanceDraft(stored));
  const [tried, setTried] = useState(false);
  const problems = maintenanceProblems(draft);
  const invalid = Object.keys(problems).length > 0;
  const dirty = JSON.stringify(draft) !== JSON.stringify(maintenanceDraft(stored));
  const save = useMutation({
    mutationFn: (patch: Record<string, unknown>) => artifactory.patchConfiguration(patch),
    onSuccess: async () => {
      setDone(t("maint.saved"));
      await client.invalidateQueries({
        queryKey: queries.keys.systemConfiguration,
      });
    },
  });
  const edit = (patch: Partial<MaintenanceDraft>) => {
    setDone("");
    setDraft((d) => ({ ...d, ...patch }));
  };
  const err = (f: MaintenanceField) => {
    const p = problems[f];
    if (!p || (p === "required" && !tried)) return undefined;
    return t(MAINTENANCE_PROBLEM_KEYS[p]);
  };
  return (
    <form
      noValidate
      aria-label={t("maint.form")}
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        setTried(true);
        if (invalid || save.isPending) return;
        const patch = maintenancePatch(stored, draft);
        if (patch) save.mutate(patch);
      }}
    >
      <div className="grid gap-4 xl:grid-cols-2">
        <FormSectionCard icon={Recycle} title={t("maint.gc")} description={t("maint.gc.description")}>
          <div className="flex flex-col gap-4">
            <CronField
              id={`${id}-gc`}
              label={t("maint.cron")}
              hint={t("maint.gc.cron.hint")}
              value={draft.gcCron}
              error={err("gcCron")}
              onChange={(gcCron) => edit({ gcCron })}
            />
            <GcRun />
          </div>
        </FormSectionCard>

        <FormSectionCard icon={Gauge} title={t("maint.quota")} description={t("maint.quota.description")}>
          <div className="flex flex-col gap-4">
            <SwitchField
              id={`${id}-quota`}
              label={t("maint.quota.enabled")}
              hint={t("maint.quota.enabled.hint")}
              checked={draft.quotaEnabled}
              onChange={(quotaEnabled) => edit({ quotaEnabled })}
            />
            <div className="grid gap-4 sm:grid-cols-2">
              <TextField
                id={`${id}-limit`}
                label={t("maint.quota.limit")}
                hint={t("maint.quota.limit.hint")}
                inputMode="numeric"
                value={draft.quotaLimit}
                disabled={!draft.quotaEnabled}
                error={err("quotaLimit")}
                onChange={(quotaLimit) => edit({ quotaLimit })}
              />
              <TextField
                id={`${id}-warning`}
                label={t("maint.quota.warning")}
                hint={t("maint.quota.warning.hint")}
                inputMode="numeric"
                value={draft.quotaWarning}
                disabled={!draft.quotaEnabled}
                error={err("quotaWarning")}
                onChange={(quotaWarning) => edit({ quotaWarning })}
              />
            </div>
          </div>
        </FormSectionCard>

        <FormSectionCard icon={Eraser} title={t("maint.cleanup")} description={t("maint.cleanup.description")}>
          <CronField
            id={`${id}-cleanup`}
            label={t("maint.cron")}
            hint={t("maint.cleanup.cron.hint")}
            value={draft.cleanupCron}
            error={err("cleanupCron")}
            onChange={(cleanupCron) => edit({ cleanupCron })}
          />
        </FormSectionCard>

        <FormSectionCard icon={Layers} title={t("maint.virtual")} description={t("maint.virtual.description")}>
          <CronField
            id={`${id}-virtual`}
            label={t("maint.cron")}
            hint={t("maint.virtual.cron.hint")}
            value={draft.virtualCleanupCron}
            error={err("virtualCleanupCron")}
            onChange={(virtualCleanupCron) => edit({ virtualCleanupCron })}
          />
        </FormSectionCard>
      </div>

      {save.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(save.error)}</AlertDescription>
        </Alert>
      ) : null}

      <SaveBar
        label={t("maint.bar")}
        dirty={dirty}
        pending={save.isPending}
        saveLabel={t("settings.save")}
        status={dirty ? (tried && invalid ? t("maint.invalid", { count: Object.keys(problems).length }) : t("settings.unsaved")) : done}
        onDiscard={() => {
          save.reset();
          setTried(false);
          setDraft(maintenanceDraft(stored));
        }}
      />
    </form>
  );
}

/** Run garbage collection now, with its result. */
function GcRun() {
  const { t } = useI18n();
  const client = useQueryClient();
  const gc = useMutation({
    mutationKey: MAINTENANCE,
    mutationFn: maintenance.runGc,
    onSettled: () => void client.invalidateQueries({ queryKey: queries.keys.tasks }),
  });
  return (
    <>
      <div className="flex flex-wrap items-center justify-end gap-2">
        <div className="mr-auto">
          <StatusLine text={gc.isPending ? t("maint.gc.pending") : gc.isSuccess ? gc.data?.trim() || t("maint.gc.done") : ""} />
        </div>
        <Button type="button" variant="outline" disabled={gc.isPending} onClick={() => gc.mutate()}>
          <Recycle aria-hidden="true" />
          {t("maint.gc.run")}
        </Button>
      </div>
      {gc.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(gc.error)}</AlertDescription>
        </Alert>
      ) : null}
    </>
  );
}

/** The GC card on a server without the system configuration: the run, no schedule. */
function GcCard() {
  const { t } = useI18n();
  return (
    <FormSectionCard icon={Recycle} title={t("maint.gc")} description={t("maint.gc.description")}>
      <div className="flex flex-col gap-4">
        <GcRun />
      </div>
    </FormSectionCard>
  );
}

type Confirm = "optimize" | "prune" | undefined;

/** Prune and optimize, each offered only when this server routes it. */
function StorageActions() {
  const canPrune = servedAll("POST /artifactory/api/system/storage/prune/start", "POST /artifactory/api/system/storage/prune/stop");
  const canOptimize = served("POST /artifactory/api/system/storage/optimize");
  if (!canPrune && !canOptimize) return null;
  return <StorageActionsCard canPrune={canPrune} canOptimize={canOptimize} />;
}

function StorageActionsCard({ canPrune, canOptimize }: { canPrune: boolean; canOptimize: boolean }) {
  const { t, locale } = useI18n();
  const client = useQueryClient();
  const [confirm, setConfirm] = useState<Confirm>();
  const status = useQuery({
    queryKey: PRUNE_STATUS,
    queryFn: ({ signal }) => maintenance.pruneStatus(signal),
    enabled: canPrune,
    // Follow a running prune.
    refetchInterval: (q) => (pruneActive(pruneState(q.state.data)) ? 3000 : false),
  });
  const after = () => {
    void client.invalidateQueries({ queryKey: PRUNE_STATUS });
    void client.invalidateQueries({ queryKey: queries.keys.tasks });
  };
  const optimize = useMutation({
    mutationKey: MAINTENANCE,
    mutationFn: maintenance.optimize,
    onSettled: after,
  });
  const start = useMutation({
    mutationKey: MAINTENANCE,
    mutationFn: maintenance.startPrune,
    onSettled: after,
  });
  const stop = useMutation({
    mutationKey: MAINTENANCE,
    mutationFn: maintenance.stopPrune,
    onSettled: after,
  });
  const state = pruneState(status.data);
  const active = pruneActive(state);
  const failure = [optimize, start, stop].find((m) => m.isError)?.error;

  let prune;
  if (status.isPending) prune = <Loading />;
  else if (status.isError) prune = <ErrorState error={status.error} onRetry={() => void status.refetch()} />;
  else {
    const s = status.data;
    const facts = [
      s.started ? t("maint.prune.started", { time: formatDate(s.started, locale) }) : "",
      s.finished && !active ? t("maint.prune.ended", { time: formatDate(s.finished, locale) }) : "",
      typeof s.removedFiles === "number" ? t("maint.prune.removed", { count: s.removedFiles }) : "",
      s.message ?? "",
    ].filter(Boolean);
    prune = (
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-sm font-medium">{t("maint.prune.status")}</span>
        <StatusBadge variant={PRUNE_VARIANT[state]}>{t(PRUNE_KEYS[state])}</StatusBadge>
        {facts.length > 0 ? <span className="text-sm text-muted-foreground">{facts.join(" · ")}</span> : null}
      </div>
    );
  }

  return (
    <FormSectionCard icon={Wrench} title={t("maint.actions")} description={t("maint.actions.description")}>
      <div className="flex flex-col gap-4">
        {canPrune ? (
          <div className="flex flex-col gap-2">
            <h3 className="text-sm font-semibold">{t("maint.prune")}</h3>
            <p className="text-sm text-muted-foreground">{t("maint.prune.description")}</p>
            <div aria-live="polite">{prune}</div>
            <div className="flex flex-wrap gap-2">
              {active ? (
                <Button
                  type="button"
                  variant="outline"
                  disabled={stop.isPending || state === "stopping"}
                  onClick={() => {
                    optimize.reset();
                    start.reset();
                    stop.mutate();
                  }}
                >
                  {t("maint.prune.stop")}
                </Button>
              ) : (
                <Button type="button" variant="outline" disabled={start.isPending || !status.isSuccess} onClick={() => setConfirm("prune")}>
                  <Trash2 aria-hidden="true" />
                  {t("maint.prune.start")}
                </Button>
              )}
            </div>
          </div>
        ) : null}
        {canOptimize ? (
          <div className={canPrune ? "flex flex-col gap-2 border-t pt-4" : "flex flex-col gap-2"}>
            <h3 className="text-sm font-semibold">{t("maint.optimize")}</h3>
            <p className="text-sm text-muted-foreground">{t("maint.optimize.description")}</p>
            <div>
              <Button type="button" variant="outline" disabled={optimize.isPending} onClick={() => setConfirm("optimize")}>
                <Gauge aria-hidden="true" />
                {t("maint.optimize.run")}
              </Button>
            </div>
          </div>
        ) : null}
        <StatusLine
          text={
            optimize.isPending || start.isPending || stop.isPending
              ? t("maint.sending")
              : optimize.isSuccess
                ? optimize.data?.trim() || t("maint.optimize.done")
                : start.isSuccess
                  ? start.data?.trim() || t("maint.prune.begun")
                  : stop.isSuccess
                    ? stop.data?.trim() || t("maint.prune.stopAsked")
                    : ""
          }
        />
        {failure ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{message(failure)}</AlertDescription>
          </Alert>
        ) : null}
      </div>
      <AlertDialog open={confirm !== undefined} onOpenChange={(o) => !o && setConfirm(undefined)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t(confirm === "prune" ? "maint.prune.confirm.title" : "maint.optimize.confirm.title")}</AlertDialogTitle>
            <AlertDialogDescription>{t(confirm === "prune" ? "maint.prune.confirm" : "maint.optimize.confirm")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              variant={confirm === "prune" ? "destructive" : "default"}
              onClick={() => {
                [optimize, start, stop].forEach((m) => m.reset());
                if (confirm === "prune") start.mutate();
                else optimize.mutate();
              }}
            >
              {t(confirm === "prune" ? "maint.prune.start" : "maint.optimize.run")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </FormSectionCard>
  );
}
