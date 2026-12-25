/**
 * Editing on the release bundle version page (task 8.3): the tag form of the
 * sidebar, the confirmations of Delete version and Rollback version, and the
 * property dialogs of the Properties tab.
 */
import { useMutation } from "@tanstack/react-query";
import { useId, useState, type FormEvent, type ReactNode } from "react";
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
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { lifecycle } from "../api";
import { keyProblem, parseValues, type PropertyRow } from "../artifacts/details/propertyModel";
import { useI18n } from "../i18n/i18n";
import { messageOf } from "../users/UserSheet";
import { TAG_MAX, tagProblem } from "./versionModel";

export type VersionRef = { name: string; version: string; project?: string };

function Refusal({ error }: { error: unknown }) {
  return (
    <Alert variant="destructive" role="alert">
      <AlertDescription>{messageOf(error)}</AlertDescription>
    </Alert>
  );
}

/** Inline tag editor: Save sets the tag, an empty tag (or Remove tag) removes it. */
export function TagForm({ target, current, onClose, onDone }: { target: VersionRef; current?: string; onClose: () => void; onDone: (message: string) => void }) {
  const { t } = useI18n();
  const id = useId();
  const [tag, setTag] = useState(current ?? "");
  const problem = tagProblem(tag);
  const save = useMutation({
    mutationFn: (value: string) =>
      value ? lifecycle.setTag(target.name, target.version, value, target.project) : lifecycle.deleteTag(target.name, target.version, target.project),
    onSuccess: (_r, value) => onDone(value ? t("bundleVersion.tag.saved", { tag: value }) : t("bundleVersion.tag.removed")),
  });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const value = tag.trim();
    if (problem || value === (current ?? "")) {
      if (!problem) onClose();
      return;
    }
    save.mutate(value);
  };
  return (
    <form onSubmit={submit} noValidate className="flex flex-col gap-2 rounded-md border p-3" onKeyDown={(e) => e.key === "Escape" && onClose()}>
      <Field data-invalid={!!problem}>
        <FieldLabel htmlFor={`${id}-tag`}>{t("bundleVersion.tag")}</FieldLabel>
        <Input
          id={`${id}-tag`}
          value={tag}
          autoFocus
          autoComplete="off"
          aria-invalid={!!problem}
          aria-describedby={`${id}-hint${problem ? ` ${id}-err` : ""}`}
          onChange={(e) => setTag(e.target.value)}
        />
        <FieldDescription id={`${id}-hint`}>{t("bundleVersion.tag.hint", { max: TAG_MAX })}</FieldDescription>
        {problem ? <FieldError id={`${id}-err`}>{t(problem === "length" ? "bundleVersion.tag.tooLong" : "bundleVersion.tag.spaces", { max: TAG_MAX })}</FieldError> : null}
      </Field>
      {save.isError ? <Refusal error={save.error} /> : null}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" size="sm" disabled={save.isPending}>
          {save.isPending ? t("bundleVersion.saving") : t("bundleVersion.tag.save")}
        </Button>
        {current ? (
          <Button type="button" size="sm" variant="outline" disabled={save.isPending} onClick={() => save.mutate("")}>
            {t("bundleVersion.tag.remove")}
          </Button>
        ) : null}
        <Button type="button" size="sm" variant="ghost" onClick={onClose}>
          {t("common.cancel")}
        </Button>
      </div>
    </form>
  );
}

/** A confirmation that stays open until the server answered, so a refusal can be shown. */
function Confirm({
  title,
  description,
  action,
  busy,
  error,
  onConfirm,
  onClose,
  children,
}: {
  title: string;
  description: string;
  action: string;
  busy: boolean;
  error: unknown;
  onConfirm: () => void;
  onClose: () => void;
  children?: ReactNode;
}) {
  const { t } = useI18n();
  return (
    <AlertDialog open onOpenChange={(o) => !o && onClose()}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{title}</AlertDialogTitle>
          <AlertDialogDescription>{description}</AlertDialogDescription>
        </AlertDialogHeader>
        {children}
        {error ? <Refusal error={error} /> : null}
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            disabled={busy}
            onClick={(e) => {
              e.preventDefault();
              onConfirm();
            }}
          >
            {action}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

export function DeleteVersionDialog({ target, onClose, onDone }: { target: VersionRef; onClose: () => void; onDone: () => void }) {
  const { t } = useI18n();
  const remove = useMutation({ mutationFn: () => lifecycle.deleteVersion(target.name, target.version, target.project), onSuccess: onDone });
  return (
    <Confirm
      title={t("bundleVersion.delete.title", { name: target.name, version: target.version })}
      description={t("bundleVersion.delete.hint")}
      action={remove.isPending ? t("bundleVersion.delete.busy") : t("bundleVersion.delete")}
      busy={remove.isPending}
      error={remove.error}
      onConfirm={() => remove.mutate()}
      onClose={onClose}
    />
  );
}

export function RollbackDialog({ target, stage, onClose, onDone }: { target: VersionRef; stage: string; onClose: () => void; onDone: (message: string) => void }) {
  const { t } = useI18n();
  const rollback = useMutation({
    mutationFn: () => lifecycle.rollback(target.name, target.version, stage, target.project),
    onSuccess: () => onDone(t("bundleVersion.rollback.done", { version: target.version, stage })),
  });
  return (
    <Confirm
      title={t("bundleVersion.rollback.title", { version: target.version, stage })}
      description={t("bundleVersion.rollback.hint", { stage })}
      action={rollback.isPending ? t("bundleVersion.rollback.busy") : t("bundleVersion.rollback")}
      busy={rollback.isPending}
      error={rollback.error}
      onConfirm={() => rollback.mutate()}
      onClose={onClose}
    />
  );
}

/** Add a property or, with `edit`, replace its values. */
export function BundlePropertyDialog({ target, edit, taken, onClose, onDone }: { target: VersionRef; edit?: PropertyRow; taken: string[]; onClose: () => void; onDone: (message: string) => void }) {
  const { t } = useI18n();
  const id = useId();
  const [key, setKey] = useState(edit?.key ?? "");
  const [values, setValues] = useState(edit?.values.join(", ") ?? "");
  const [touched, setTouched] = useState(false);
  const name = edit?.key ?? key.trim();
  const save = useMutation({
    mutationFn: () =>
      lifecycle.patchVersion({ release_bundle_name: target.name, release_bundle_version: target.version, properties: { [name]: parseValues(values) } }, target.project),
    onSuccess: () => onDone(t("bundleVersion.props.saved", { name })),
  });
  const keyIssue = edit ? undefined : keyProblem(key) ?? (taken.includes(key.trim()) ? "taken" : undefined);
  const noValues = parseValues(values).length === 0;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (!keyIssue && !noValues) save.mutate();
  };
  const keyError = { required: "bundleVersion.props.nameRequired", invalid: "bundleVersion.props.nameInvalid", taken: "bundleVersion.props.nameTaken" } as const;
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")}>
        <form onSubmit={submit} noValidate className="flex flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{edit ? t("bundleVersion.props.editTitle", { name: edit.key }) : t("bundleVersion.props.addTitle")}</DialogTitle>
            <DialogDescription>{t("bundleVersion.props.dialogHint", { name: target.name, version: target.version })}</DialogDescription>
          </DialogHeader>
          {edit ? null : (
            <Field data-invalid={touched && !!keyIssue}>
              <FieldLabel htmlFor={`${id}-key`}>{t("bundleVersion.props.name")}</FieldLabel>
              <Input
                id={`${id}-key`}
                value={key}
                autoComplete="off"
                aria-invalid={touched && !!keyIssue}
                aria-describedby={touched && keyIssue ? `${id}-key-err` : undefined}
                onChange={(e) => setKey(e.target.value)}
              />
              {touched && keyIssue ? <FieldError id={`${id}-key-err`}>{t(keyError[keyIssue])}</FieldError> : null}
            </Field>
          )}
          <Field data-invalid={touched && noValues}>
            <FieldLabel htmlFor={`${id}-values`}>{t("bundleVersion.props.values")}</FieldLabel>
            <Input
              id={`${id}-values`}
              value={values}
              autoComplete="off"
              aria-invalid={touched && noValues}
              aria-describedby={`${id}-values-hint${touched && noValues ? ` ${id}-values-err` : ""}`}
              onChange={(e) => setValues(e.target.value)}
            />
            <FieldDescription id={`${id}-values-hint`}>{t("bundleVersion.props.valuesHint")}</FieldDescription>
            {touched && noValues ? <FieldError id={`${id}-values-err`}>{t("bundleVersion.props.valuesRequired")}</FieldError> : null}
          </Field>
          {save.isError ? <Refusal error={save.error} /> : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("bundleVersion.saving") : t("bundleVersion.props.save")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function DeletePropertyDialog({ target, row, onClose, onDone }: { target: VersionRef; row: PropertyRow; onClose: () => void; onDone: (message: string) => void }) {
  const { t } = useI18n();
  const remove = useMutation({
    mutationFn: () => lifecycle.patchVersion({ release_bundle_name: target.name, release_bundle_version: target.version, deleted_properties: [row.key] }, target.project),
    onSuccess: () => onDone(t("bundleVersion.props.deleted", { name: row.key })),
  });
  return (
    <Confirm
      title={t("bundleVersion.props.deleteTitle", { name: row.key })}
      description={t("bundleVersion.props.deleteHint", { version: target.version })}
      action={t("bundleVersion.props.delete")}
      busy={remove.isPending}
      error={remove.error}
      onConfirm={() => remove.mutate()}
      onClose={onClose}
    />
  );
}
