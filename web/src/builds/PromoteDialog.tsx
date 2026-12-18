/**
 * Promote a build run (task 7.2, admins only): record a status and copy or
 * move the run's artifacts (and dependencies) into a target repository. A dry
 * run reports what would happen without changing anything. Refusals stay in
 * the dialog.
 */
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { builds } from "../api/builds";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField, TextField } from "../repositories/fields";
import { Refusal } from "./BuildDialogs";
import { buildKeys } from "./queries";
import { promoteBody, promoteProblems, type PromoteDraft } from "./runModel";

const EMPTY: PromoteDraft = { status: "", comment: "", sourceRepo: "", targetRepo: "", copy: true, artifacts: true, dependencies: false, dryRun: false };

export function PromoteDialog({
  name,
  number,
  project,
  onClose,
  onDone,
}: {
  name: string;
  number: string;
  project?: string;
  onClose: () => void;
  onDone: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [draft, setDraft] = useState<PromoteDraft>(EMPTY);
  const [touched, setTouched] = useState(false);
  const problems = promoteProblems(draft);
  const set = <K extends keyof PromoteDraft>(k: K, v: PromoteDraft[K]) => setDraft((d) => ({ ...d, [k]: v }));
  const save = useMutation({
    mutationFn: () => builds.promote(name, number, promoteBody(draft), project),
    onSuccess: () => {
      const target = draft.targetRepo.trim();
      if (draft.dryRun) onDone(t("builds.promote.dryDone", { status: draft.status.trim() }));
      else onDone(target ? t("builds.promote.doneTo", { status: draft.status.trim(), repo: target }) : t("builds.promote.done", { status: draft.status.trim() }));
    },
    onSettled: () => (draft.dryRun ? undefined : client.invalidateQueries({ queryKey: buildKeys.all })),
  });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (Object.keys(problems).length === 0) save.mutate();
  };
  const err = (k: keyof typeof problems) => (touched && problems[k] ? t(`builds.promote.problem.${k}.${problems[k]}` as MessageKey) : undefined);
  const title = t("builds.promote.title", { name, number });
  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{t("builds.promote.hint")}</DialogDescription>
        </DialogHeader>
        <form noValidate onSubmit={submit} aria-label={title} className="flex flex-col gap-3">
          <TextField id="promote-status" label={t("builds.promote.status")} hint={t("builds.promote.status.hint")} value={draft.status} onChange={(v) => set("status", v)} error={err("status")} />
          <TextField id="promote-comment" label={t("builds.promote.comment")} value={draft.comment} onChange={(v) => set("comment", v)} multiline />
          <TextField
            id="promote-target"
            label={t("builds.promote.target")}
            hint={t("builds.promote.target.hint")}
            value={draft.targetRepo}
            onChange={(v) => set("targetRepo", v)}
            error={err("targetRepo")}
          />
          <TextField
            id="promote-source"
            label={t("builds.promote.source")}
            hint={t("builds.promote.source.hint")}
            value={draft.sourceRepo}
            onChange={(v) => set("sourceRepo", v)}
            error={err("sourceRepo")}
          />
          <SwitchField id="promote-copy" label={t("builds.promote.copy")} hint={t("builds.promote.copy.hint")} checked={draft.copy} onChange={(v) => set("copy", v)} />
          <SwitchField id="promote-artifacts" label={t("builds.promote.artifacts")} checked={draft.artifacts} onChange={(v) => set("artifacts", v)} />
          <SwitchField id="promote-dependencies" label={t("builds.promote.dependencies")} checked={draft.dependencies} onChange={(v) => set("dependencies", v)} />
          <SwitchField id="promote-dry" label={t("builds.promote.dryRun")} hint={t("builds.promote.dryRun.hint")} checked={draft.dryRun} onChange={(v) => set("dryRun", v)} />
          {save.isError ? <Refusal error={save.error} /> : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("users.saving") : draft.dryRun ? t("builds.promote.submitDry") : t("builds.promote.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
