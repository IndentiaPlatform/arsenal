/**
 * Create, rename and delete of an environment (task 6.4), global
 * (`project` undefined) or of one project. Refusals stay in the dialog.
 */
import { useMutation, useQueryClient } from "@tanstack/react-query";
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
import { environments, queries } from "../api";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { TextField } from "../repositories/fields";
import { messageOf } from "../users/UserSheet";
import { environmentProblem, projectPrefix } from "./model";

const PROBLEM_KEYS: Record<string, MessageKey> = {
  required: "environments.problem.required",
  invalid: "environments.problem.invalid",
  taken: "environments.problem.taken",
};

/** `current` undefined = new environment. `existing` = every name it may not take (global and the project's). */
export function EnvironmentDialog({
  project,
  current,
  existing,
  onClose,
  onSaved,
}: {
  project?: string;
  current?: string;
  existing: string[];
  onClose: () => void;
  onSaved: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const creating = current === undefined;
  const [name, setName] = useState(() => current ?? (project ? projectPrefix(project) : ""));
  const [touched, setTouched] = useState(false);
  const problem = environmentProblem(name, existing, current);
  const shown = touched && problem && problem !== "unchanged" ? t(PROBLEM_KEYS[problem]) : undefined;

  const save = useMutation({
    mutationFn: () => (creating ? environments.create(name.trim(), project) : environments.rename(current ?? "", name.trim(), project)),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: queries.keys.environments });
      onSaved(creating ? t("environments.created", { name: name.trim() }) : t("environments.renamed", { from: current, name: name.trim() }));
      onClose();
    },
  });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (problem) return;
    save.mutate();
  };

  const title = creating
    ? t(project ? "environments.new.project.title" : "environments.new.title", { project: project ?? "" })
    : t("environments.rename.title", { name: current });
  const hint = project ? t("environments.field.name.projectHint", { prefix: projectPrefix(project) }) : t("environments.field.name.hint");
  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>
            {creating ? t(project ? "environments.new.project.hint" : "environments.new.hint", { project: project ?? "" }) : t("environments.rename.hint")}
          </DialogDescription>
        </DialogHeader>
        <form noValidate onSubmit={submit} aria-label={title} className="flex flex-col gap-4">
          <TextField
            id="environment-name"
            label={t(creating ? "environments.field.name" : "environments.field.newName")}
            value={name}
            onChange={(v) => {
              setName(v);
              setTouched(true);
            }}
            autoComplete="off"
            hint={hint}
            error={shown}
          />
          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{messageOf(save.error)}</AlertDescription>
            </Alert>
          ) : null}
          {touched && problem === "unchanged" ? (
            <p role="status" className="text-sm text-muted-foreground">
              {t("environments.unchanged")}
            </p>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("users.saving") : t(creating ? "environments.create" : "environments.rename")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function DeleteEnvironmentDialog({
  project,
  name,
  onClose,
  onDeleted,
}: {
  project?: string;
  name: string;
  onClose: () => void;
  onDeleted: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const remove = useMutation({
    mutationFn: () => environments.remove(name, project),
    onSuccess: () => onDeleted(t("environments.deleted", { name })),
    onSettled: () => client.invalidateQueries({ queryKey: queries.keys.environments }),
  });
  return (
    <AlertDialog open onOpenChange={(o) => (o ? null : onClose())}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("environments.delete.title", { name })}</AlertDialogTitle>
          <AlertDialogDescription>
            {project ? t("environments.delete.projectHint", { project }) : t("environments.delete.hint")}
          </AlertDialogDescription>
        </AlertDialogHeader>
        {remove.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{messageOf(remove.error)}</AlertDescription>
          </Alert>
        ) : null}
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
