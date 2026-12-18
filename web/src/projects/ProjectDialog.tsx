/**
 * Create and Edit settings dialog of a project (task 6.1): name, key (new
 * projects only; follows the name until typed), description, storage quota
 * in GB and what the project's admins may do. A new project is one `POST`;
 * an edit `PUT`s only the fields that changed.
 */
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { projects, queries, type Project } from "../api";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField, TextField } from "../repositories/fields";
import { messageOf } from "../users/UserSheet";
import {
  PRIVILEGES,
  emptyProjectDraft,
  projectBody,
  projectChanges,
  projectDraftOf,
  projectProblems,
  withName,
  type ProjectDraft,
} from "./model";
import { PRIVILEGE_KEYS } from "./labels";

const PROBLEM_KEYS: Record<string, MessageKey> = {
  "name.required": "projects.problem.nameRequired",
  "name.taken": "projects.problem.nameTaken",
  "key.required": "projects.problem.keyRequired",
  "key.invalid": "projects.problem.keyInvalid",
  "key.taken": "projects.problem.keyTaken",
  "quota.invalid": "projects.problem.quotaInvalid",
  "quota.tooLarge": "projects.problem.quotaTooLarge",
};

/** `project` undefined = new project. `existing` = every project (for the unique key and name checks). */
export function ProjectDialog({
  project,
  existing,
  onClose,
  onSaved,
}: {
  project?: Project;
  existing: Project[];
  onClose: () => void;
  onSaved: (message: string, key: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const creating = project === undefined;
  const [initial] = useState<ProjectDraft>(() => (project ? projectDraftOf(project) : emptyProjectDraft()));
  const [draft, setDraft] = useState(initial);
  const [touched, setTouched] = useState(false);
  const [unchanged, setUnchanged] = useState(false);
  const set = (patch: Partial<ProjectDraft>) => {
    setUnchanged(false);
    setDraft((d) => ({ ...d, ...patch }));
  };
  const others = existing.filter((p) => p.project_key !== project?.project_key);
  const problems = projectProblems(draft, creating, others);
  const problem = (k: keyof typeof problems) => {
    const code = problems[k];
    return code && touched ? t(PROBLEM_KEYS[`${k}.${code}`]) : undefined;
  };

  const save = useMutation({
    mutationFn: () => (creating ? projects.create(projectBody(draft)) : projects.update(initial.key, projectChanges(initial, draft))),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: queries.keys.projects });
      onSaved(t(creating ? "projects.created" : "projects.saved", { name: draft.name.trim() }), draft.key);
      onClose();
    },
  });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (Object.keys(problems).length > 0) return;
    if (!creating && Object.keys(projectChanges(initial, draft)).length === 0) {
      setUnchanged(true);
      return;
    }
    save.mutate();
  };

  const title = creating ? t("projects.new.title") : t("projects.edit.title", { name: initial.name || initial.key });
  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{creating ? t("projects.new.hint") : t("projects.edit.hint", { key: initial.key })}</DialogDescription>
        </DialogHeader>
        <form noValidate onSubmit={submit} aria-label={title} className="flex flex-col gap-4">
          <TextField
            id="project-name"
            label={t("projects.field.name")}
            value={draft.name}
            onChange={(name) => set(creating ? withName(draft, name) : { name })}
            autoComplete="off"
            error={problem("name")}
          />
          {creating ? (
            <TextField
              id="project-key"
              label={t("projects.field.key")}
              value={draft.key}
              onChange={(key) => set({ key: key.trim(), keyEdited: true })}
              autoComplete="off"
              hint={t("projects.field.key.hint")}
              error={problem("key")}
            />
          ) : null}
          <TextField id="project-description" label={t("projects.field.description")} value={draft.description} onChange={(description) => set({ description })} multiline />
          <TextField
            id="project-quota"
            label={t("projects.field.quota")}
            value={draft.quotaGb}
            onChange={(quotaGb) => set({ quotaGb })}
            type="text"
            autoComplete="off"
            hint={t("projects.field.quota.hint")}
            error={problem("quota")}
          />
          <FormSectionCard title={t("projects.field.privileges")} description={t("projects.field.privileges.hint")}>
            {PRIVILEGES.map((k) => (
              <SwitchField
                key={k}
                id={`project-${k}`}
                label={t(PRIVILEGE_KEYS[k])}
                checked={draft.privileges[k]}
                onChange={(on) => set({ privileges: { ...draft.privileges, [k]: on } })}
              />
            ))}
          </FormSectionCard>
          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{messageOf(save.error)}</AlertDescription>
            </Alert>
          ) : null}
          {unchanged ? (
            <p role="status" className="text-sm text-muted-foreground">
              {t("projects.unchanged")}
            </p>
          ) : null}
          {touched && Object.keys(problems).length ? (
            <p role="alert" className="text-sm text-destructive">
              {t("users.problem.fix")}
            </p>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("users.saving") : creating ? t("projects.create") : t("users.save")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
