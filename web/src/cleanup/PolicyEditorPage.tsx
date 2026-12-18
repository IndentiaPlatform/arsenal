/**
 * `/admin/cleanup/new/<kind>` and `/admin/cleanup/<kind>/<key>` (task 9.9):
 * create or edit a cleanup policy in four steps: basics (key, description,
 * project), what it looks at (repositories, package types and packages;
 * builds; release bundles), conditions (age, last download, keep last N) and
 * schedule (cron, enabled, items limit, longest run). Steps are checked as
 * the user goes; the server's refusal is shown with the draft kept.
 *
 * `GET/POST/PUT /artifactory/api/cleanup/<kind>/policies/{key}`.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft } from "lucide-react";
import { useId, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { FormSectionCard, FormWizard, type FormWizardStep } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { cleanup, queries, type CleanupPolicy, type PolicyKind } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { NameChipsField } from "../components/NameChipsField";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { CronField } from "../maintenance/MaintenancePage";
import { PACKAGE_TYPES } from "../repositories/editorModel";
import { SwitchField, TextField } from "../repositories/fields";
import { message } from "../settings/shared";
import { cleanupKeys, KIND_LABEL } from "./CleanupPage";
import { isPolicyKind, policyDraft, policyFromDraft, policyProblems, POLICY_KEY_MAX, readPolicies, stepValid, type PolicyDraft, type PolicyField, type PolicyProblem } from "./model";

const PROBLEM: Partial<Record<PolicyProblem, MessageKey>> = {
  required: "cleanup.problem.required",
  pattern: "cleanup.problem.pattern",
  tooLong: "cleanup.problem.tooLong",
  taken: "cleanup.problem.taken",
  number: "cleanup.problem.number",
  invalid: "repl.cron.invalid",
  none: "cleanup.problem.none",
};

function BackLink() {
  const { t } = useI18n();
  const [project] = useProjectScope();
  return (
    <Button asChild variant="ghost" size="sm">
      <Link to={withScope("/admin/cleanup", project)}>
        <ArrowLeft aria-hidden="true" />
        {t("cleanup.back")}
      </Link>
    </Button>
  );
}

export function PolicyEditorPage() {
  const { t } = useI18n();
  const params = useParams();
  const kind = params.kind;
  const key = params.key;
  const isNew = key === undefined;
  const stored = useQuery({
    queryKey: [...cleanupKeys.policies, kind, key],
    queryFn: ({ signal }) => cleanup.get(kind as PolicyKind, key ?? "", signal),
    enabled: !isNew && isPolicyKind(kind),
  });
  const view = useQuery({ queryKey: cleanupKeys.policies, queryFn: ({ signal }) => cleanup.view(signal), enabled: isNew });

  let body;
  if (!isPolicyKind(kind)) body = <ErrorState error={new Error(t("cleanup.kind.unknown", { kind: kind ?? "" }))} />;
  else if (!isNew && stored.isPending) body = <Loading />;
  else if (!isNew && stored.isError) body = <ErrorState error={stored.error} onRetry={() => void stored.refetch()} />;
  else
    body = (
      <PolicyWizard
        key={`${kind}:${key ?? ""}:${stored.dataUpdatedAt}`}
        kind={kind}
        stored={isNew ? undefined : stored.data}
        taken={readPolicies(view.data).map((p) => p.key)}
      />
    );
  return (
    <section className="flex flex-col gap-4">
      <div>
        <BackLink />
      </div>
      <PageHeading
        title={isNew ? t("cleanup.new.title", { kind: isPolicyKind(kind) ? t(KIND_LABEL[kind]) : "" }) : t("cleanup.edit.title", { key: key ?? "" })}
        description={t("cleanup.editor.description")}
      />
      {body}
    </section>
  );
}

function PolicyWizard({ kind, stored, taken }: { kind: PolicyKind; stored?: CleanupPolicy; taken: string[] }) {
  const { t } = useI18n();
  const id = useId();
  const navigate = useNavigate();
  const client = useQueryClient();
  const [project] = useProjectScope();
  const isNew = !stored;
  const [draft, setDraft] = useState<PolicyDraft>(() => policyDraft(kind, stored, project));
  const [step, setStep] = useState(0);
  const [keyTouched, setKeyTouched] = useState(false);
  const projects = useQuery(queries.projects());
  const problems = policyProblems(draft, taken, isNew);
  const set = (p: Partial<PolicyDraft>) => setDraft((d) => ({ ...d, ...p }));
  const save = useMutation({
    mutationFn: (p: CleanupPolicy) => (isNew ? cleanup.create(kind, p) : cleanup.update(kind, p)),
    onSuccess: async (_r, p) => {
      await client.invalidateQueries({ queryKey: ["cleanup"] });
      navigate(withScope("/admin/cleanup", project), { state: { done: p.key } });
    },
  });
  /** Errors show as the user types; a missing key only once the key was touched (Continue stays disabled meanwhile). */
  const err = (f: PolicyField) => {
    const p = problems[f];
    if (!p || (p === "required" && !keyTouched)) return undefined;
    const k = PROBLEM[p];
    return k ? t(k, { max: POLICY_KEY_MAX }) : undefined;
  };
  const words = (base: "cleanup.include" | "cleanup.exclude") => t(`${base}.${kind}` as MessageKey);
  const chips = (field: "include" | "exclude" | "includePackages" | "excludePackages" | "excludePromotedEnvironments", label: string, hint: string, error?: string) => (
    <NameChipsField
      id={`${id}-${field}`}
      label={label}
      names={draft[field]}
      onChange={(names) => set({ [field]: names })}
      noneText={t("cleanup.none")}
      addLabel={t("cleanup.add", { what: label })}
      removeLabel={(n) => t("cleanup.removeName", { name: n })}
      hint={hint}
      invalid={error}
    />
  );
  const typesErr = err("packageTypes");
  const conditionsErr = err("conditions");

  const steps: FormWizardStep[] = [
    {
      id: "basics",
      title: t("cleanup.step.basics"),
      valid: stepValid(problems, 0),
      content: (
        <FormSectionCard title={t("cleanup.step.basics")}>
          <div className="flex flex-col gap-4">
            <TextField
              id={`${id}-key`}
              label={t("cleanup.field.key")}
              value={draft.key}
              onChange={(v) => {
                setKeyTouched(true);
                set({ key: v });
              }}
              readOnly={!isNew}
              autoComplete="off"
              hint={isNew ? t("cleanup.field.key.hint", { max: POLICY_KEY_MAX }) : t("cleanup.field.key.locked")}
              error={err("key")}
            />
            <TextField id={`${id}-description`} label={t("cleanup.field.description")} value={draft.description} onChange={(v) => set({ description: v })} multiline error={err("description")} />
            <Field>
              <FieldLabel htmlFor={`${id}-project`}>{t("cleanup.field.project")}</FieldLabel>
              <NativeSelect id={`${id}-project`} value={draft.projectKey} onChange={(e) => set({ projectKey: e.target.value })} aria-describedby={`${id}-project-hint`}>
                <NativeSelectOption value="">{t("cleanup.global")}</NativeSelectOption>
                {(projects.data ?? []).map((p) => (
                  <NativeSelectOption key={p.project_key} value={p.project_key}>
                    {p.display_name || p.project_key}
                  </NativeSelectOption>
                ))}
                {draft.projectKey && !(projects.data ?? []).some((p) => p.project_key === draft.projectKey) ? (
                  <NativeSelectOption value={draft.projectKey}>{draft.projectKey}</NativeSelectOption>
                ) : null}
              </NativeSelect>
              <FieldDescription id={`${id}-project-hint`}>{t("cleanup.field.project.hint")}</FieldDescription>
            </Field>
            {draft.projectKey ? null : (
              <SwitchField
                id={`${id}-allProjects`}
                label={t("cleanup.field.allProjects")}
                hint={t("cleanup.field.allProjects.hint")}
                checked={draft.allProjects}
                onChange={(allProjects) => set({ allProjects })}
              />
            )}
          </div>
        </FormSectionCard>
      ),
    },
    {
      id: "scope",
      title: t("cleanup.step.scope"),
      valid: stepValid(problems, 1),
      content: (
        <FormSectionCard title={t("cleanup.step.scope")}>
          <div className="flex flex-col gap-4">
            {chips("include", words("cleanup.include"), t("cleanup.patterns.hint"), err("include"))}
            {chips("exclude", words("cleanup.exclude"), t("cleanup.patterns.hint"))}
            {kind === "packages" ? (
              <>
                <fieldset className="flex flex-col gap-2" aria-describedby={typesErr ? `${id}-types-err` : undefined}>
                  <legend className="mb-1 text-sm font-medium">{t("cleanup.field.packageTypes")}</legend>
                  <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
                    {PACKAGE_TYPES.map((pt) => (
                      <label key={pt.id} className="flex items-center gap-2 text-sm">
                        <Checkbox
                          checked={draft.packageTypes.includes(pt.id)}
                          onCheckedChange={(on) => set({ packageTypes: on === true ? [...draft.packageTypes, pt.id] : draft.packageTypes.filter((x) => x !== pt.id) })}
                        />
                        {pt.label}
                      </label>
                    ))}
                  </div>
                  {typesErr ? <FieldError id={`${id}-types-err`}>{typesErr}</FieldError> : null}
                </fieldset>
                {chips("includePackages", t("cleanup.field.includePackages"), t("cleanup.patterns.hint"), err("includePackages"))}
                {chips("excludePackages", t("cleanup.field.excludePackages"), t("cleanup.patterns.hint"))}
              </>
            ) : null}
          </div>
        </FormSectionCard>
      ),
    },
    {
      id: "conditions",
      title: t("cleanup.step.conditions"),
      valid: stepValid(problems, 2),
      content: (
        <FormSectionCard title={t("cleanup.step.conditions")} description={t("cleanup.conditions.hint")}>
          <div className="flex flex-col gap-4">
            <TextField
              id={`${id}-created`}
              label={t("cleanup.field.createdBefore")}
              hint={t("cleanup.field.months.hint")}
              value={draft.createdBeforeMonths}
              onChange={(v) => set({ createdBeforeMonths: v })}
              inputMode="numeric"
              error={err("createdBeforeMonths")}
            />
            {kind === "packages" ? (
              <TextField
                id={`${id}-downloaded`}
                label={t("cleanup.field.lastDownloaded")}
                hint={t("cleanup.field.months.hint")}
                value={draft.lastDownloadedBeforeMonths}
                onChange={(v) => set({ lastDownloadedBeforeMonths: v })}
                inputMode="numeric"
                error={err("lastDownloadedBeforeMonths")}
              />
            ) : null}
            <TextField
              id={`${id}-keep`}
              label={t(kind === "builds" ? "cleanup.field.keepBuilds" : "cleanup.field.keepVersions")}
              hint={t("cleanup.field.keep.hint")}
              value={draft.keepLast}
              onChange={(v) => set({ keepLast: v })}
              inputMode="numeric"
              error={err("keepLast")}
            />
            {kind === "builds" ? (
              <SwitchField
                id={`${id}-deleteArtifacts`}
                label={t("cleanup.field.deleteArtifacts")}
                hint={t("cleanup.field.deleteArtifacts.hint")}
                checked={draft.deleteArtifacts}
                onChange={(deleteArtifacts) => set({ deleteArtifacts })}
              />
            ) : null}
            {kind === "bundles" ? chips("excludePromotedEnvironments", t("cleanup.field.keepPromoted"), t("cleanup.field.keepPromoted.hint")) : null}
            {conditionsErr ? (
              <Alert variant="destructive" role="alert">
                <AlertDescription>{t("cleanup.problem.conditions")}</AlertDescription>
              </Alert>
            ) : null}
          </div>
        </FormSectionCard>
      ),
    },
    {
      id: "schedule",
      title: t("cleanup.step.schedule"),
      valid: stepValid(problems, 3) && !save.isPending,
      content: (
        <FormSectionCard title={t("cleanup.step.schedule")}>
          <div className="flex flex-col gap-4">
            <CronField id={`${id}-cron`} label={t("maint.cron")} hint={t("cleanup.field.cron.hint")} value={draft.cronExp} error={err("cronExp")} onChange={(cronExp) => set({ cronExp })} />
            <SwitchField id={`${id}-enabled`} label={t("cleanup.field.enabled")} hint={t("cleanup.field.enabled.hint")} checked={draft.enabled} onChange={(enabled) => set({ enabled })} />
            <TextField
              id={`${id}-items`}
              label={t("cleanup.field.itemsLimit")}
              hint={t("cleanup.field.optional")}
              value={draft.itemsLimit}
              onChange={(v) => set({ itemsLimit: v })}
              inputMode="numeric"
              error={err("itemsLimit")}
            />
            <TextField
              id={`${id}-duration`}
              label={t("cleanup.field.duration")}
              hint={t("cleanup.field.optional")}
              value={draft.durationMinutes}
              onChange={(v) => set({ durationMinutes: v })}
              inputMode="numeric"
              error={err("durationMinutes")}
            />
            {kind === "packages" ? (
              <SwitchField
                id={`${id}-skipTrash`}
                label={t("cleanup.field.skipTrash")}
                hint={t("cleanup.field.skipTrash.hint")}
                checked={draft.skipTrashcan}
                onChange={(skipTrashcan) => set({ skipTrashcan })}
              />
            ) : null}
            {save.isError ? (
              <Alert variant="destructive" role="alert">
                <AlertDescription>{message(save.error)}</AlertDescription>
              </Alert>
            ) : null}
          </div>
        </FormSectionCard>
      ),
    },
  ];

  const canReach = (i: number) => steps.slice(0, i).every((s) => s.valid !== false);
  return (
    <FormWizard
      steps={steps}
      currentStep={step}
      onStepChange={(i) => {
        if (i <= step || canReach(i)) setStep(i);
      }}
      onComplete={() => {
        if (Object.keys(problems).length === 0 && !save.isPending) save.mutate(policyFromDraft(draft, stored));
      }}
      continueLabel={t("repoEdit.continue")}
      backLabel={t("repoEdit.backStep")}
      completeLabel={isNew ? t("cleanup.createSubmit") : t("cleanup.saveSubmit")}
    />
  );
}
