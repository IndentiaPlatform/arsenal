/**
 * New promotion (task 8.4): a dialog with two tabs, **Promotion stage**
 * (target stage, optional signing key, copy or move) and **Target
 * repositories** (repositories to include or exclude, overwrite). Promote
 * sends it asynchronously; the dialog then follows the promotion's status
 * and shows the result of each gate. Opened from the stages board and from
 * Actions › Promote on the version page.
 */
import { useMutation, useQuery } from "@tanstack/react-query";
import { CheckCircle2, XCircle } from "lucide-react";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Field, FieldDescription, FieldError, FieldLabel, FieldLegend, FieldSet } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { RadioGroup, RadioGroupItem } from "@indentia/ui/primitives/radio-group";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { lifecycle } from "../api";
import type { PromotionEvaluation } from "../api/types";
import { NameChipsField } from "../components/NameChipsField";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { messageOf } from "../users/UserSheet";
import { statusVariant } from "./model";
import { useStatusLabel } from "./ReleaseBundlesPage";
import { hasProblem, nextStage, promotionFailed, promotionProblems, promotionRunning, type PromotionDraft } from "./stagesModel";
import type { VersionRef } from "./VersionDialogs";
import { gatePassed } from "./versionModel";

type Started = { id?: string; stage: string };

export function PromoteDialog({
  target,
  current,
  stages,
  initialStage,
  onClose,
  onPromoted,
}: {
  target: VersionRef;
  /** The stage the version is in now (not offered as a target). */
  current?: string;
  /** The lifecycle's promotable stages, in order. */
  stages: string[];
  /** Stage picked beforehand; by default the stage after `current`. */
  initialStage?: string;
  onClose: () => void;
  /** The promotion finished (or was accepted without a status to follow): refresh the bundle. */
  onPromoted: () => void;
}) {
  const { t } = useI18n();
  const [started, setStarted] = useState<Started | null>(null);
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{t("promote.title", { name: target.name, version: target.version })}</DialogTitle>
          <DialogDescription>{current ? t("promote.current", { stage: current }) : t("promote.unassigned")}</DialogDescription>
        </DialogHeader>
        {started ? (
          <PromotionResult target={target} started={started} onClose={onClose} onPromoted={onPromoted} />
        ) : (
          <PromotionForm target={target} current={current} stages={stages} initialStage={initialStage} onClose={onClose} onStarted={setStarted} />
        )}
      </DialogContent>
    </Dialog>
  );
}

function PromotionForm({
  target,
  current,
  stages,
  initialStage,
  onClose,
  onStarted,
}: {
  target: VersionRef;
  current?: string;
  stages: string[];
  initialStage?: string;
  onClose: () => void;
  onStarted: (s: Started) => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const options = stages.filter((s) => s !== current);
  const [tab, setTab] = useState<"stage" | "repositories">("stage");
  const [touched, setTouched] = useState(false);
  const [draft, setDraft] = useState<PromotionDraft>(() => ({
    stage: initialStage && options.includes(initialStage) ? initialStage : (nextStage(stages, current) ?? options[0] ?? ""),
    signingKey: "",
    operation: "copy",
    include: [],
    exclude: [],
    overwrite: false,
  }));
  const set = <K extends keyof PromotionDraft>(k: K, v: PromotionDraft[K]) => setDraft((d) => ({ ...d, [k]: v }));
  const problems = promotionProblems(draft, current);
  const shown = touched ? problems : { overlap: problems.overlap, signingKey: problems.signingKey };

  const promote = useMutation({
    mutationFn: () =>
      lifecycle.promote(
        target.name,
        target.version,
        {
          environment: draft.stage,
          included_repository_keys: draft.include.length ? draft.include : undefined,
          excluded_repository_keys: draft.exclude.length ? draft.exclude : undefined,
          overwrite_existing_artifacts: draft.overwrite,
        },
        { project: target.project, operation: draft.operation, signingKey: draft.signingKey.trim() || undefined },
      ),
    onSuccess: (answer) => {
      const millis = answer?.created_millis ?? (Date.parse(answer?.created ?? "") || undefined);
      onStarted({ id: millis === undefined ? undefined : String(millis), stage: draft.stage });
    },
  });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (problems.stage || problems.signingKey) setTab("stage");
    else if (problems.overlap) setTab("repositories");
    if (!hasProblem(problems)) promote.mutate();
  };

  if (options.length === 0) {
    return (
      <>
        <Alert role="status">
          <AlertTitle>{t("promote.noStages")}</AlertTitle>
          <AlertDescription>{t("promote.noStages.hint")}</AlertDescription>
        </Alert>
        <DialogFooter>
          <Button type="button" variant="outline" onClick={onClose}>
            {t("common.close")}
          </Button>
        </DialogFooter>
      </>
    );
  }

  const stageError = shown.stage === "required" ? t("promote.stage.required") : shown.stage === "current" ? t("promote.stage.current", { stage: current ?? "" }) : "";
  return (
    <form onSubmit={submit} noValidate className="flex flex-col gap-4">
      <Tabs value={tab} onValueChange={(v) => setTab(v as typeof tab)}>
        <TabsList variant="line" aria-label={t("promote.tabs")}>
          <TabsTrigger value="stage">{t("promote.tab.stage")}</TabsTrigger>
          <TabsTrigger value="repositories">{t("promote.tab.repositories")}</TabsTrigger>
        </TabsList>
        <TabsContent value="stage" forceMount hidden={tab !== "stage"} className="flex flex-col gap-4 pt-4">
          <Field data-invalid={!!stageError}>
            <FieldLabel htmlFor={`${id}-stage`}>{t("promote.stage")}</FieldLabel>
            <NativeSelect
              id={`${id}-stage`}
              value={draft.stage}
              className="w-full"
              aria-invalid={!!stageError}
              aria-describedby={stageError ? `${id}-stage-err` : undefined}
              onChange={(e) => set("stage", e.target.value)}
            >
              <NativeSelectOption value="">{t("promote.stage.pick")}</NativeSelectOption>
              {options.map((s) => (
                <NativeSelectOption key={s} value={s}>
                  {s}
                </NativeSelectOption>
              ))}
            </NativeSelect>
            {stageError ? <FieldError id={`${id}-stage-err`}>{stageError}</FieldError> : null}
          </Field>
          <Field data-invalid={!!shown.signingKey}>
            <FieldLabel htmlFor={`${id}-key`}>{t("promote.key")}</FieldLabel>
            <Input
              id={`${id}-key`}
              value={draft.signingKey}
              autoComplete="off"
              aria-invalid={!!shown.signingKey}
              aria-describedby={`${id}-key-hint${shown.signingKey ? ` ${id}-key-err` : ""}`}
              onChange={(e) => set("signingKey", e.target.value)}
            />
            <FieldDescription id={`${id}-key-hint`}>{t("promote.key.hint")}</FieldDescription>
            {shown.signingKey ? <FieldError id={`${id}-key-err`}>{t("promote.key.spaces")}</FieldError> : null}
          </Field>
          <FieldSet>
            <FieldLegend variant="label">{t("promote.operation")}</FieldLegend>
            <RadioGroup value={draft.operation} onValueChange={(v) => set("operation", v as PromotionDraft["operation"])} aria-label={t("promote.operation")}>
              {(["copy", "move"] as const).map((op) => (
                <div key={op} className="flex items-start gap-2">
                  <RadioGroupItem id={`${id}-op-${op}`} value={op} aria-describedby={`${id}-op-${op}-hint`} />
                  <div className="flex flex-col">
                    <Label htmlFor={`${id}-op-${op}`}>{t(op === "copy" ? "promote.operation.copy" : "promote.operation.move")}</Label>
                    <span id={`${id}-op-${op}-hint`} className="text-xs text-muted-foreground">
                      {t(op === "copy" ? "promote.operation.copy.hint" : "promote.operation.move.hint")}
                    </span>
                  </div>
                </div>
              ))}
            </RadioGroup>
          </FieldSet>
        </TabsContent>
        <TabsContent value="repositories" forceMount hidden={tab !== "repositories"} className="flex flex-col gap-4 pt-4">
          <p className="text-sm text-muted-foreground">{t("promote.repos.hint")}</p>
          <NameChipsField
            id={`${id}-include`}
            label={t("promote.include")}
            names={draft.include}
            onChange={(v) => set("include", v)}
            noneText={t("promote.include.none")}
            addLabel={t("promote.repo.add")}
            removeLabel={(n) => t("promote.repo.remove", { name: n })}
            hint={t("promote.include.hint")}
          />
          <NameChipsField
            id={`${id}-exclude`}
            label={t("promote.exclude")}
            names={draft.exclude}
            onChange={(v) => set("exclude", v)}
            noneText={t("promote.exclude.none")}
            addLabel={t("promote.repo.add")}
            removeLabel={(n) => t("promote.repo.remove", { name: n })}
            hint={t("promote.exclude.hint")}
            invalid={shown.overlap ? t("promote.overlap", { names: shown.overlap.join(", ") }) : undefined}
          />
          <div className="flex items-start gap-2">
            <Checkbox id={`${id}-overwrite`} checked={draft.overwrite} onCheckedChange={(v) => set("overwrite", v === true)} aria-describedby={`${id}-overwrite-hint`} />
            <div className="flex flex-col">
              <Label htmlFor={`${id}-overwrite`}>{t("promote.overwrite")}</Label>
              <span id={`${id}-overwrite-hint`} className="text-xs text-muted-foreground">
                {t("promote.overwrite.hint")}
              </span>
            </div>
          </div>
        </TabsContent>
      </Tabs>
      {promote.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{messageOf(promote.error)}</AlertDescription>
        </Alert>
      ) : null}
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onClose}>
          {t("common.cancel")}
        </Button>
        <Button type="submit" disabled={promote.isPending}>
          {promote.isPending ? t("promote.busy") : t("promote.submit")}
        </Button>
      </DialogFooter>
    </form>
  );
}

function Gate({ gate }: { gate: PromotionEvaluation }) {
  const { t } = useI18n();
  const passed = gatePassed(gate);
  const Icon = passed ? CheckCircle2 : XCircle;
  return (
    <li className="flex items-start gap-2 text-sm">
      <Icon aria-hidden="true" className={passed ? "mt-0.5 size-4 shrink-0 text-emerald-600" : "mt-0.5 size-4 shrink-0 text-destructive"} />
      <span>
        <span className="font-medium">{gate.name}</span> <span className="text-muted-foreground">{passed ? t("promote.gate.passed") : t("promote.gate.failed")}</span>
        {gate.message ? <span className="block text-xs text-muted-foreground">{gate.message}</span> : null}
      </span>
    </li>
  );
}

/** Follows the promotion until it is done and shows its gates. */
function PromotionResult({ target, started, onClose, onPromoted }: { target: VersionRef; started: Started; onClose: () => void; onPromoted: () => void }) {
  const { t } = useI18n();
  const statusLabel = useStatusLabel();
  const id = started.id;
  const status = useQuery({
    queryKey: ["release-bundles", "promotion-status", target.project ?? null, target.name, target.version, id ?? ""],
    queryFn: ({ signal }) => lifecycle.promotionStatus(target.name, target.version, id ?? "", target.project, signal),
    enabled: !!id,
    refetchInterval: (q) => (promotionRunning(q.state.data?.status) ? 2000 : false),
  });
  const running = !!id && (status.isPending || promotionRunning(status.data?.status));
  const reported = useRef(false);
  useEffect(() => {
    if (!running && !status.isError && !reported.current) {
      reported.current = true;
      onPromoted();
    }
  }, [running, status.isError, onPromoted]);

  let body;
  if (!id) body = <p role="status">{t("promote.accepted", { stage: started.stage })}</p>;
  else if (status.isPending) {
    body = (
      <div className="flex flex-col gap-1">
        <p className="text-sm">{t("promote.following", { stage: started.stage })}</p>
        <Loading />
      </div>
    );
  }
  else if (status.isError) body = <ErrorState error={status.error} onRetry={() => void status.refetch()} />;
  else {
    const s = status.data;
    const failed = promotionFailed(s?.status);
    const messages = (s?.messages ?? []).map((m) => m?.text || m?.message || "").filter(Boolean);
    const gates = (s?.evaluations ?? []).filter((g) => g?.name);
    let headline;
    if (promotionRunning(s?.status)) headline = t("promote.following", { stage: started.stage });
    else if (failed) headline = t("promote.failed", { stage: started.stage });
    else headline = t("promote.done", { version: target.version, stage: started.stage });
    body = (
      <div className="flex flex-col gap-3">
        <p role="status" className="flex flex-wrap items-center gap-2 text-sm">
          {s?.status ? (
            <StatusBadge variant={statusVariant(s.status)} textCase="normal">
              {statusLabel(s.status)}
            </StatusBadge>
          ) : null}
          {headline}
        </p>
        {gates.length ? (
          <section aria-label={t("promote.gates")} className="flex flex-col gap-1">
            <h3 className="text-sm font-medium">{t("promote.gates")}</h3>
            <ul className="flex flex-col gap-1">
              {gates.map((g) => (
                <Gate key={g.name} gate={g} />
              ))}
            </ul>
          </section>
        ) : null}
        {messages.length ? (
          <Alert variant={failed ? "destructive" : "default"}>
            <AlertDescription>
              <ul>
                {messages.map((m) => (
                  <li key={m}>{m}</li>
                ))}
              </ul>
            </AlertDescription>
          </Alert>
        ) : null}
      </div>
    );
  }
  return (
    <>
      {body}
      <DialogFooter>
        <Button type="button" onClick={onClose}>
          {running ? t("promote.background") : t("promote.close")}
        </Button>
      </DialogFooter>
    </>
  );
}
