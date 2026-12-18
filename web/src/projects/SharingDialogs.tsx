/**
 * Dialogs of task 6.3: **Assign to project** (`PUT …/_/attach/repositories/{repo}/{project}`),
 * a confirmed repository action (remove from project, stop sharing) and the
 * two-step **Project sharing** wizard (`PUT/DELETE …/_/share/repositories/{repo}/{project}`).
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useId, useState, type FormEvent } from "react";
import { FormWizard } from "@indentia/ui/ops/forms";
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
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Field, FieldDescription, FieldError, FieldLabel, FieldLegend, FieldSet } from "@indentia/ui/primitives/field";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { RadioGroup, RadioGroupItem } from "@indentia/ui/primitives/radio-group";
import { projects, queries } from "../api";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import { useLabelled } from "../repositories/RepositoryEditorPage";
import { messageOf } from "../users/UserSheet";
import { projectName } from "./model";
import { sharingCalls, sharingDraftOf, sharingProblem, sharingTargets, toggleProject, type Consumer, type SharingCall, type SharingDraft } from "./sharing";

/** Assignment changes the storage usage per project and the repository lists. */
async function refreshAssignment(client: ReturnType<typeof useQueryClient>) {
  await Promise.all([client.invalidateQueries({ queryKey: queries.keys.projectRepositories }), client.invalidateQueries({ queryKey: ["repositories"] })]);
}

/** Pick a project for a repository without one. */
export function AssignRepositoryDialog({ repo, onClose, onDone }: { repo: string; onClose: () => void; onDone: (message: string) => void }) {
  const { t } = useI18n();
  const id = useId();
  const client = useQueryClient();
  const list = useQuery(queries.projects());
  const [project, setProject] = useState("");
  const [checked, setChecked] = useState(false);
  const assign = useMutation({
    mutationFn: () => projects.attachRepository(repo, project),
    onSuccess: async () => {
      await refreshAssignment(client);
      onDone(t("sharing.assigned", { repo, project }));
      onClose();
    },
  });
  const missing = !project;
  function submit(e: FormEvent) {
    e.preventDefault();
    setChecked(true);
    if (!missing) assign.mutate();
  }
  const options = [...(list.data ?? [])].sort((a, b) => projectName(a).localeCompare(projectName(b)));
  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")}>
        <form onSubmit={submit} noValidate className="flex flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{t("sharing.assign.title", { repo })}</DialogTitle>
            <DialogDescription>{t("sharing.assign.hint")}</DialogDescription>
          </DialogHeader>
          {list.isPending ? (
            <Loading />
          ) : list.isError ? (
            <ErrorState error={list.error} onRetry={() => void list.refetch()} />
          ) : options.length === 0 ? (
            <p className="text-sm text-muted-foreground">{t("sharing.assign.noProjects")}</p>
          ) : (
            <Field data-invalid={checked && missing}>
              <FieldLabel htmlFor={`${id}-project`}>{t("sharing.field.project")}</FieldLabel>
              <NativeSelect
                id={`${id}-project`}
                value={project}
                className="w-full"
                aria-invalid={checked && missing ? true : undefined}
                aria-describedby={checked && missing ? `${id}-project-error` : undefined}
                onChange={(e) => setProject(e.target.value)}
              >
                <NativeSelectOption value="">{t("sharing.field.project.choose")}</NativeSelectOption>
                {options.map((p) => (
                  <NativeSelectOption key={p.project_key} value={p.project_key}>
                    {projectName(p)} ({p.project_key})
                  </NativeSelectOption>
                ))}
              </NativeSelect>
              {checked && missing ? <FieldError id={`${id}-project-error`}>{t("sharing.field.project.required")}</FieldError> : null}
            </Field>
          )}
          {assign.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{messageOf(assign.error)}</AlertDescription>
            </Alert>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={assign.isPending || !options.length}>
              {t("sharing.action.assign")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** A confirmed repository action that stays open and shows the refusal when the server says no. */
export function ConfirmRepositoryDialog({
  title,
  hint,
  action,
  run,
  onClose,
  onDone,
}: {
  title: string;
  hint: string;
  action: string;
  run: () => Promise<unknown>;
  onClose: () => void;
  onDone: () => Promise<void> | void;
}) {
  const { t } = useI18n();
  const go = useMutation({
    mutationFn: run,
    onSuccess: async () => {
      await onDone();
      onClose();
    },
  });
  return (
    <AlertDialog open onOpenChange={(o) => (o ? null : onClose())}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{title}</AlertDialogTitle>
          <AlertDialogDescription>{hint}</AlertDialogDescription>
        </AlertDialogHeader>
        {go.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{messageOf(go.error)}</AlertDescription>
          </Alert>
        ) : null}
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            disabled={go.isPending}
            onClick={(e) => {
              // Stay open until the server answered, so a refusal can be shown.
              e.preventDefault();
              go.mutate();
            }}
          >
            {action}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

/** Take a repository out of its project. */
export function DetachRepositoryDialog({
  repo,
  project,
  onClose,
  onDone,
}: {
  repo: string;
  project: string;
  onClose: () => void;
  onDone: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  return (
    <ConfirmRepositoryDialog
      title={t("sharing.detach.title", { repo })}
      hint={t("sharing.detach.hint", { repo, project })}
      action={t("sharing.action.detach")}
      run={() => projects.detachRepository(repo)}
      onClose={onClose}
      onDone={async () => {
        await refreshAssignment(client);
        onDone(t("sharing.detached", { repo, project }));
      }}
    />
  );
}

/** Stop sharing a repository with one project. */
export function UnshareRepositoryDialog({
  repo,
  project,
  onClose,
  onDone,
}: {
  repo: string;
  project: string;
  onClose: () => void;
  onDone: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  return (
    <ConfirmRepositoryDialog
      title={t("sharing.unshare.title", { repo })}
      hint={t("sharing.unshare.hint", { repo, project })}
      action={t("sharing.action.unshare")}
      run={() => projects.unshareRepository(repo, project)}
      onClose={onClose}
      onDone={async () => {
        await client.invalidateQueries({ queryKey: queries.keys.projectSharing });
        onDone(t("sharing.unshared", { repo, project }));
      }}
    />
  );
}

type CallFailure = { call: SharingCall; message: string };

/**
 * **Project sharing** of one repository: step 1 the permission (read, or read
 * and annotate) and the projects (all but the owner, or picked ones), step 2
 * a review of the calls; Share sends them one by one and lists refusals.
 */
/** The sharing dialog lists a repository's consumer projects: offered only on a server that routes that list. */
export const sharingServed = () => served("GET /artifactory/api/admin/repositories/:p/projectScopedConsumers");

export function ProjectSharingDialog({
  repo,
  owner,
  onClose,
  onDone,
}: {
  repo: string;
  owner?: string;
  onClose: () => void;
  onDone: (message: string) => void;
}) {
  const { t } = useI18n();
  const list = useQuery(queries.projects());
  const consumers = useQuery(queries.repositoryConsumers(repo));
  const failed = [list, consumers].find((q) => q.isError);
  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle>{t("sharing.title", { repo })}</DialogTitle>
          <DialogDescription>{owner ? t("sharing.hint.owner", { project: owner }) : t("sharing.hint")}</DialogDescription>
        </DialogHeader>
        {list.isPending || consumers.isPending ? (
          <Loading />
        ) : failed ? (
          <ErrorState error={failed.error} onRetry={() => void failed.refetch()} />
        ) : (
          <SharingWizard
            repo={repo}
            targets={sharingTargets(
              (list.data ?? []).map((p) => p.project_key),
              owner,
            )}
            names={Object.fromEntries((list.data ?? []).map((p) => [p.project_key, projectName(p)]))}
            current={consumers.data ?? []}
            onClose={onClose}
            onDone={onDone}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}

function SharingWizard({
  repo,
  targets,
  names,
  current,
  onClose,
  onDone,
}: {
  repo: string;
  targets: string[];
  names: Record<string, string>;
  current: Consumer[];
  onClose: () => void;
  onDone: (message: string) => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const client = useQueryClient();
  const [draft, setDraft] = useState<SharingDraft>(() => sharingDraftOf(current, targets));
  const [step, setStep] = useState(0);
  const [failures, setFailures] = useState<CallFailure[]>([]);
  const wizard = useLabelled('nav[aria-label="Wizard steps"]', t("sharing.steps"));
  const problem = sharingProblem(draft, targets, current);
  const calls = sharingCalls(draft, targets, current);
  const nameOf = (p: string) => (names[p] && names[p] !== p ? `${names[p]} (${p})` : p);

  const apply = useMutation({
    mutationFn: async () => {
      const bad: CallFailure[] = [];
      for (const call of calls) {
        try {
          if (call.kind === "share") await projects.shareRepository(repo, call.project, call.readOnly);
          else await projects.unshareRepository(repo, call.project);
        } catch (e) {
          bad.push({ call, message: messageOf(e) });
        }
      }
      return bad;
    },
    onSuccess: async (bad) => {
      await client.invalidateQueries({ queryKey: queries.keys.projectSharing });
      const done = calls.length - bad.length;
      if (!bad.length) {
        onDone(t("sharing.done", { repo, count: done }));
        onClose();
        return;
      }
      if (done) onDone(t("sharing.done", { repo, count: done }));
      setFailures(bad);
    },
  });

  const permissionLabel = (p: "read" | "annotate") => t(p === "read" ? "sharing.permission.read" : "sharing.permission.annotate");

  const steps = [
    {
      id: "permissions",
      title: t("sharing.step.permissions"),
      description: t("sharing.step.permissions.hint"),
      valid: !problem,
      content: (
        <div className="flex flex-col gap-5">
          <FieldSet>
            <FieldLegend variant="label">{t("sharing.field.permission")}</FieldLegend>
            <RadioGroup
              value={draft.permission}
              onValueChange={(v) => setDraft((d) => ({ ...d, permission: v === "annotate" ? "annotate" : "read" }))}
              aria-label={t("sharing.field.permission")}
            >
              {(["read", "annotate"] as const).map((p) => (
                <div key={p} className="flex items-start gap-2">
                  <RadioGroupItem id={`${id}-perm-${p}`} value={p} aria-describedby={`${id}-perm-${p}-hint`} />
                  <div className="flex flex-col gap-0.5">
                    <Label htmlFor={`${id}-perm-${p}`}>{permissionLabel(p)}</Label>
                    <span id={`${id}-perm-${p}-hint`} className="text-xs text-muted-foreground">
                      {t(p === "read" ? "sharing.permission.read.hint" : "sharing.permission.annotate.hint")}
                    </span>
                  </div>
                </div>
              ))}
            </RadioGroup>
          </FieldSet>
          {targets.length === 0 ? (
            <Alert role="note">
              <AlertDescription>{t("sharing.noTargets")}</AlertDescription>
            </Alert>
          ) : (
            <FieldSet aria-invalid={problem === "required" ? true : undefined}>
              <FieldLegend variant="label">{t("sharing.field.projects")}</FieldLegend>
              <RadioGroup
                value={draft.scope}
                onValueChange={(v) => setDraft((d) => ({ ...d, scope: v === "all" ? "all" : "some" }))}
                aria-label={t("sharing.field.projects")}
              >
                <div className="flex items-center gap-2">
                  <RadioGroupItem id={`${id}-scope-all`} value="all" />
                  <Label htmlFor={`${id}-scope-all`}>{t("sharing.scope.all", { count: targets.length })}</Label>
                </div>
                <div className="flex items-center gap-2">
                  <RadioGroupItem id={`${id}-scope-some`} value="some" />
                  <Label htmlFor={`${id}-scope-some`}>{t("sharing.scope.some")}</Label>
                </div>
              </RadioGroup>
              {draft.scope === "some" ? (
                <ul aria-label={t("sharing.field.pick")} className="flex max-h-56 flex-col gap-2 overflow-y-auto rounded-md border p-3">
                  {targets.map((p, i) => {
                    const now = current.find((c) => c.project === p);
                    return (
                      <li key={p} className="flex items-center gap-2">
                        <Checkbox
                          id={`${id}-p-${i}`}
                          checked={draft.projects.includes(p)}
                          onCheckedChange={(on) => setDraft((d) => ({ ...d, projects: toggleProject(d.projects, p, on === true) }))}
                        />
                        <Label htmlFor={`${id}-p-${i}`} className="flex flex-wrap items-center gap-2">
                          {nameOf(p)}
                          {now ? <Badge variant="secondary">{t("sharing.sharedNow", { permission: permissionLabel(now.permission) })}</Badge> : null}
                        </Label>
                      </li>
                    );
                  })}
                </ul>
              ) : null}
              {problem === "required" ? <FieldError>{t("sharing.field.projects.required")}</FieldError> : null}
              <FieldDescription>{t("sharing.field.projects.hint")}</FieldDescription>
            </FieldSet>
          )}
        </div>
      ),
    },
    {
      id: "review",
      title: t("sharing.step.review"),
      description: t("sharing.step.review.hint"),
      valid: !problem && calls.length > 0 && !apply.isPending,
      content: (
        <div className="flex flex-col gap-3">
          {calls.length === 0 ? (
            <p className="text-sm text-muted-foreground">{t("sharing.review.nothing")}</p>
          ) : (
            <ul aria-label={t("sharing.review.list")} className="flex flex-col gap-1 text-sm">
              {calls.map((c) => (
                <li key={`${c.kind}-${c.project}`}>
                  {c.kind === "share"
                    ? t("sharing.review.share", { project: nameOf(c.project), permission: permissionLabel(c.readOnly ? "read" : "annotate") })
                    : t("sharing.review.unshare", { project: nameOf(c.project) })}
                </li>
              ))}
            </ul>
          )}
          {apply.isPending ? (
            <p role="status" className="text-sm text-muted-foreground">
              {t("sharing.applying")}
            </p>
          ) : null}
          {failures.length ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>
                <span>{t("sharing.failed")}</span>
                <ul className="list-disc pl-6">
                  {failures.map((f) => (
                    <li key={`${f.call.kind}-${f.call.project}`}>
                      <span className="font-mono">{f.call.project}</span>: {f.message}
                    </li>
                  ))}
                </ul>
              </AlertDescription>
            </Alert>
          ) : null}
          {apply.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{messageOf(apply.error)}</AlertDescription>
            </Alert>
          ) : null}
        </div>
      ),
    },
  ];

  return (
    <div className="flex flex-col gap-3">
      <div ref={wizard}>
        <FormWizard
          steps={steps}
          currentStep={step}
          // Review opens only once the first step is valid (see UI-GAPS 3.2).
          onStepChange={(i) => {
            if (i <= step || !problem) {
              setFailures([]);
              setStep(i);
            }
          }}
          onComplete={() => {
            setFailures([]);
            apply.mutate();
          }}
          continueLabel={t("repoEdit.continue")}
          backLabel={t("repoEdit.backStep")}
          completeLabel={t("sharing.action.share")}
        />
      </div>
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onClose}>
          {failures.length ? t("common.close") : t("common.cancel")}
        </Button>
      </DialogFooter>
    </div>
  );
}
