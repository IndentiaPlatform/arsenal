/**
 * Create, edit (repositories) and delete of a stage (task 8.6), global
 * (`project` undefined) or of one project. Refusals stay in the dialog.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";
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
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { FieldDescription, FieldLabel, FieldLegend, FieldSet } from "@indentia/ui/primitives/field";
import { RadioGroup, RadioGroupItem } from "@indentia/ui/primitives/radio-group";
import { stages } from "../api";
import { NameChipsField } from "../components/NameChipsField";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { TextField } from "../repositories/fields";
import { messageOf } from "../users/UserSheet";
import { repositoryKeys, stageProblem, type StageProblem } from "./model";
import { stageKeys, stageOne } from "./queries";

const PROBLEM_KEYS: Record<StageProblem, MessageKey> = {
  required: "lifecycle.problem.required",
  invalid: "lifecycle.problem.invalid",
  prefix: "lifecycle.problem.prefix",
  reserved: "lifecycle.problem.reserved",
  taken: "lifecycle.problem.taken",
};

const CATEGORIES = ["promote", "code"] as const;

function useInvalidate() {
  const client = useQueryClient();
  return () => Promise.all([client.invalidateQueries({ queryKey: stageKeys.all }), client.invalidateQueries({ queryKey: ["lifecycle"] })]);
}

function RepositoriesField({ keys, onChange }: { keys: string[]; onChange: (keys: string[]) => void }) {
  const { t } = useI18n();
  return (
    <NameChipsField
      id="stage-repositories"
      label={t("lifecycle.field.repositories")}
      names={keys}
      onChange={(next) => onChange(repositoryKeys(next))}
      noneText={t("lifecycle.field.repositories.none")}
      addLabel={t("lifecycle.field.repositories.add")}
      removeLabel={(key) => t("lifecycle.field.repositories.remove", { key })}
      hint={t("lifecycle.field.repositories.hint")}
      tags
    />
  );
}

function Refusal({ error }: { error: unknown }) {
  return (
    <Alert variant="destructive" role="alert">
      <AlertDescription>{messageOf(error)}</AlertDescription>
    </Alert>
  );
}

/** A new stage of the global scope (`project` undefined) or of a project. `existing` = every stage name in the scope. */
export function CreateStageDialog({
  project,
  existing,
  onClose,
  onSaved,
}: {
  project?: string;
  existing: string[];
  onClose: () => void;
  onSaved: (message: string) => void;
}) {
  const { t } = useI18n();
  const invalidate = useInvalidate();
  const [name, setName] = useState(project ? `${project}-` : "");
  const [category, setCategory] = useState<(typeof CATEGORIES)[number]>("promote");
  const [repos, setRepos] = useState<string[]>([]);
  const [touched, setTouched] = useState(false);
  const problem = stageProblem(name, existing, project);
  const shown = touched && problem ? t(PROBLEM_KEYS[problem], { prefix: `${project ?? ""}-` }) : undefined;

  const save = useMutation({
    mutationFn: () =>
      stages.create({ name: name.trim(), scope: project ? "project" : "global", project_key: project, category, repositories: repos }),
    onSuccess: async () => {
      await invalidate();
      onSaved(t("lifecycle.stage.created", { name: name.trim() }));
      onClose();
    },
  });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (problem) {
      document.getElementById("stage-name")?.focus();
      return;
    }
    save.mutate();
  };

  const title = project ? t("lifecycle.stage.new.project", { project }) : t("lifecycle.stage.new.global");
  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{t("lifecycle.stage.new.hint")}</DialogDescription>
        </DialogHeader>
        <form noValidate onSubmit={submit} aria-label={title} className="flex flex-col gap-4">
          <TextField
            id="stage-name"
            label={t("lifecycle.field.name")}
            value={name}
            onChange={(v) => {
              setName(v);
              setTouched(true);
            }}
            autoComplete="off"
            hint={project ? t("lifecycle.field.name.projectHint", { prefix: `${project}-` }) : t("lifecycle.field.name.hint")}
            error={shown}
          />
          <FieldSet>
            <FieldLegend variant="label">{t("lifecycle.field.category")}</FieldLegend>
            <RadioGroup value={category} onValueChange={(v) => setCategory(v as typeof category)} aria-label={t("lifecycle.field.category")}>
              {CATEGORIES.map((c) => (
                <div key={c} className="flex items-start gap-2">
                  <RadioGroupItem id={`stage-category-${c}`} value={c} aria-describedby={`stage-category-${c}-hint`} />
                  <div className="flex flex-col gap-0.5">
                    <FieldLabel htmlFor={`stage-category-${c}`} className="font-normal">
                      {t(`lifecycle.category.${c}` as MessageKey)}
                    </FieldLabel>
                    <FieldDescription id={`stage-category-${c}-hint`}>{t(`lifecycle.category.${c}.hint` as MessageKey)}</FieldDescription>
                  </div>
                </div>
              ))}
            </RadioGroup>
          </FieldSet>
          <RepositoriesField keys={repos} onChange={setRepos} />
          {save.isError ? <Refusal error={save.error} /> : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("users.saving") : t("lifecycle.stage.create")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** Edit the repositories assigned to a stage; the stage is read fresh from `GET /stages/{name}`. */
export function EditStageDialog({
  project,
  name,
  onClose,
  onSaved,
}: {
  project?: string;
  name: string;
  onClose: () => void;
  onSaved: (message: string) => void;
}) {
  const { t } = useI18n();
  const stage = useQuery(stageOne(name, project));
  const title = t("lifecycle.stage.edit.title", { name });
  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{t("lifecycle.stage.edit.hint")}</DialogDescription>
        </DialogHeader>
        {stage.isPending ? (
          <Loading />
        ) : stage.isError ? (
          <ErrorState error={stage.error} onRetry={() => void stage.refetch()} />
        ) : (
          <EditStageForm
            project={project}
            name={name}
            title={title}
            category={(stage.data.category ?? "promote").toLowerCase() === "code" ? "code" : "promote"}
            initial={repositoryKeys(stage.data.repositories ?? [])}
            onClose={onClose}
            onSaved={onSaved}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}

function EditStageForm({
  project,
  name,
  title,
  category,
  initial,
  onClose,
  onSaved,
}: {
  project?: string;
  name: string;
  title: string;
  category: "promote" | "code";
  initial: string[];
  onClose: () => void;
  onSaved: (message: string) => void;
}) {
  const { t } = useI18n();
  const invalidate = useInvalidate();
  const [repos, setRepos] = useState(initial);
  const save = useMutation({
    mutationFn: () => stages.update(name, { repositories: repos }, project),
    onSuccess: async () => {
      await invalidate();
      onSaved(t("lifecycle.stage.saved", { name }));
      onClose();
    },
  });
  return (
    <form
      noValidate
      aria-label={title}
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        save.mutate();
      }}
    >
      <TextField id="stage-name" label={t("lifecycle.field.name")} value={name} onChange={() => undefined} readOnly hint={t("lifecycle.field.name.readOnly")} />
      <p className="text-sm">
        <span className="font-medium">{t("lifecycle.field.category")}: </span>
        {t(`lifecycle.category.${category}` as MessageKey)}
      </p>
      <RepositoriesField keys={repos} onChange={setRepos} />
      {save.isError ? <Refusal error={save.error} /> : null}
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onClose}>
          {t("common.cancel")}
        </Button>
        <Button type="submit" disabled={save.isPending}>
          {save.isPending ? t("users.saving") : t("lifecycle.save")}
        </Button>
      </DialogFooter>
    </form>
  );
}

export function DeleteStageDialog({
  project,
  name,
  attached,
  onClose,
  onDeleted,
}: {
  project?: string;
  name: string;
  attached: boolean;
  onClose: () => void;
  onDeleted: (message: string) => void;
}) {
  const { t } = useI18n();
  const invalidate = useInvalidate();
  const remove = useMutation({
    mutationFn: () => stages.remove(name, project),
    onSuccess: () => onDeleted(t("lifecycle.stage.deleted", { name })),
    onSettled: () => invalidate(),
  });
  return (
    <AlertDialog open onOpenChange={(o) => (o ? null : onClose())}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("lifecycle.stage.delete.title", { name })}</AlertDialogTitle>
          <AlertDialogDescription>{t(attached ? "lifecycle.stage.delete.attached" : "lifecycle.stage.delete.hint")}</AlertDialogDescription>
        </AlertDialogHeader>
        {remove.isError ? <Refusal error={remove.error} /> : null}
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            disabled={remove.isPending}
            onClick={(e) => {
              // Stay open until the server answered, so a refusal can be shown.
              e.preventDefault();
              remove.mutate();
            }}
          >
            {t("users.action.delete")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
