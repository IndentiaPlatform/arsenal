/**
 * Admin dialogs of the build pages (task 7.1): publish build-info files,
 * delete runs, rename a build and discard old runs. Refusals stay in the dialog.
 */
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useRef, useState, type FormEvent } from "react";
import { FileUpload } from "@indentia/ui/components/file-upload";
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
import { Label } from "@indentia/ui/primitives/label";
import { builds } from "../api/builds";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { TextField } from "../repositories/fields";
import { messageOf } from "../users/UserSheet";
import { keepProblem, parseBuildInfo, renameProblem } from "./model";
import { buildKeys } from "./queries";

/** A labelled checkbox. */
export function CheckField({ id, label, checked, onChange }: { id: string; label: string; checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <div className="flex items-center gap-2">
      <Checkbox id={id} checked={checked} onCheckedChange={(v) => onChange(v === true)} />
      <Label htmlFor={id}>{label}</Label>
    </div>
  );
}

export function Refusal({ error }: { error: unknown }) {
  return (
    <Alert variant="destructive" role="alert">
      <AlertDescription>{messageOf(error)}</AlertDescription>
    </Alert>
  );
}

/** Publishes build-info JSON files into the project's build-info repository; `onClose` gets how many were published. */
export function UploadBuildInfoDialog({ project, onClose }: { project?: string; onClose: (published: number) => void }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const published = useRef(0);
  const onUpload = async (file: File) => {
    const parsed = parseBuildInfo(await file.text());
    if ("problem" in parsed) throw new Error(t(`builds.upload.problem.${parsed.problem}` as MessageKey));
    await builds.upload(parsed.info.text, project);
    published.current += 1;
    await client.invalidateQueries({ queryKey: buildKeys.all });
  };
  const close = () => onClose(published.current);
  return (
    <Dialog open onOpenChange={(o) => (o ? null : close())}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t("builds.upload.title")}</DialogTitle>
          <DialogDescription>{project ? t("builds.upload.hint.project", { project }) : t("builds.upload.hint")}</DialogDescription>
        </DialogHeader>
        <FileUpload
          onUpload={onUpload}
          accept={{ "application/json": [".json"] }}
          removable={false}
          label={t("builds.upload.drop")}
          hint={t("builds.upload.dropHint")}
          labels={{
            pending: t("builds.upload.status.pending"),
            uploading: t("builds.upload.status.uploading"),
            done: t("builds.upload.status.done"),
            error: t("builds.upload.status.error"),
          }}
        />
        <DialogFooter>
          <Button type="button" variant="outline" onClick={close}>
            {t("common.close")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Deletes the chosen runs (`all`: every run, so the build goes), optionally with their artifacts. */
export function DeleteRunsDialog({
  name,
  numbers,
  all,
  project,
  onClose,
  onDeleted,
}: {
  name: string;
  numbers: string[];
  all: boolean;
  project?: string;
  onClose: () => void;
  onDeleted: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [artifacts, setArtifacts] = useState(false);
  const remove = useMutation({
    mutationFn: () => builds.remove({ project, buildName: name, buildNumbers: numbers, deleteArtifacts: artifacts, deleteAll: all }),
    onSuccess: () => onDeleted(all ? t("builds.delete.doneAll", { name }) : t("builds.delete.done", { count: numbers.length, name })),
    onSettled: () => client.invalidateQueries({ queryKey: buildKeys.all }),
  });
  return (
    <AlertDialog open onOpenChange={(o) => (o ? null : onClose())}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{all ? t("builds.delete.titleAll", { name }) : t("builds.delete.title", { count: numbers.length, name })}</AlertDialogTitle>
          <AlertDialogDescription>
            {all ? t("builds.delete.hintAll") : t("builds.delete.hint", { numbers: numbers.map((n) => `#${n}`).join(", ") })}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <CheckField id="builds-delete-artifacts" label={t("builds.delete.artifacts")} checked={artifacts} onChange={setArtifacts} />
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

const RENAME_KEYS: Record<string, MessageKey> = {
  required: "builds.rename.problem.required",
  invalid: "builds.rename.problem.invalid",
  taken: "builds.rename.problem.taken",
};

export function RenameBuildDialog({
  name,
  existing,
  project,
  onClose,
  onRenamed,
}: {
  name: string;
  existing: string[];
  project?: string;
  onClose: () => void;
  onRenamed: (to: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [to, setTo] = useState(name);
  const [touched, setTouched] = useState(false);
  const problem = renameProblem(to, name, existing);
  const save = useMutation({
    mutationFn: () => builds.rename(name, to.trim(), project),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: buildKeys.all });
      onRenamed(to.trim());
    },
  });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (!problem) save.mutate();
  };
  const title = t("builds.rename.title", { name });
  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{t("builds.rename.hint")}</DialogDescription>
        </DialogHeader>
        <form noValidate onSubmit={submit} aria-label={title} className="flex flex-col gap-4">
          <TextField
            id="build-rename"
            label={t("builds.rename.field")}
            value={to}
            onChange={(v) => {
              setTo(v);
              setTouched(true);
            }}
            autoComplete="off"
            error={touched && problem && problem !== "unchanged" ? t(RENAME_KEYS[problem]) : undefined}
          />
          {touched && problem === "unchanged" ? (
            <p role="status" className="text-sm text-muted-foreground">
              {t("builds.rename.unchanged")}
            </p>
          ) : null}
          {save.isError ? <Refusal error={save.error} /> : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("users.saving") : t("builds.rename.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** Keeps the newest runs of a build and discards the others. */
export function RetentionDialog({
  name,
  runs,
  project,
  onClose,
  onDone,
}: {
  name: string;
  runs: number;
  project?: string;
  onClose: () => void;
  onDone: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [count, setCount] = useState(String(Math.max(1, runs)));
  const [artifacts, setArtifacts] = useState(false);
  const [touched, setTouched] = useState(false);
  const problem = keepProblem(count);
  const save = useMutation({
    mutationFn: () => builds.retention(name, { count: Number(count), deleteBuildArtifacts: artifacts }, project),
    onSuccess: () => onDone(t("builds.retention.done", { name, count: Number(count) })),
    onSettled: () => client.invalidateQueries({ queryKey: buildKeys.all }),
  });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (!problem) save.mutate();
  };
  const title = t("builds.retention.title", { name });
  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{t("builds.retention.hint", { runs })}</DialogDescription>
        </DialogHeader>
        <form noValidate onSubmit={submit} aria-label={title} className="flex flex-col gap-4">
          <TextField
            id="build-keep"
            type="number"
            label={t("builds.retention.count")}
            value={count}
            onChange={(v) => {
              setCount(v);
              setTouched(true);
            }}
            error={touched && problem ? t(`builds.retention.problem.${problem}` as MessageKey) : undefined}
          />
          <CheckField id="build-keep-artifacts" label={t("builds.delete.artifacts")} checked={artifacts} onChange={setArtifacts} />
          {save.isError ? <Refusal error={save.error} /> : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" variant="destructive" disabled={save.isPending}>
              {save.isPending ? t("users.saving") : t("builds.retention.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
