import { useId, useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Pencil, Plus, Trash2 } from "lucide-react";
import { DataTable } from "@indentia/ui/ops/data";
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
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@indentia/ui/primitives/dialog";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Label } from "@indentia/ui/primitives/label";
import { Switch } from "@indentia/ui/primitives/switch";
import { artifactory, queries } from "../../api";
import { ErrorState, Loading } from "../../components/State";
import { useI18n } from "../../i18n/i18n";
import { keyProblem, parseValues, propertyRows, type PropertyRow } from "./propertyModel";

type Target = { repo: string; path: string; isFolder: boolean };

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** "Apply to everything under this folder", only offered for folders. */
function RecursiveSwitch({ checked, onChange }: { checked: boolean; onChange: (v: boolean) => void }) {
  const { t } = useI18n();
  const id = useId();
  return (
    <div className="flex items-center gap-2">
      <Switch id={id} checked={checked} onCheckedChange={onChange} />
      <Label htmlFor={id}>{t("artifacts.props.recursive")}</Label>
    </div>
  );
}

/** Add a property (name + values) or, with `edit`, replace the values of one. */
function PropertyDialog({
  target,
  edit,
  open,
  onOpenChange,
  onDone,
}: {
  target: Target;
  edit?: PropertyRow;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onDone: (message: string) => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const [key, setKey] = useState(edit?.key ?? "");
  const [values, setValues] = useState(edit?.values.join(", ") ?? "");
  const [recursive, setRecursive] = useState(false);
  const [touched, setTouched] = useState(false);
  const save = useMutation({
    mutationFn: () => {
      const vs = parseValues(values);
      return edit
        ? artifactory.patchProperties(target.repo, target.path, { [edit.key]: vs.join(",") }, recursive)
        : artifactory.setProperties(target.repo, target.path, { [key.trim()]: vs }, recursive);
    },
    onSuccess: () => onDone(t("artifacts.props.saved", { name: edit?.key ?? key.trim() })),
  });

  const problem = edit ? undefined : keyProblem(key);
  const noValues = parseValues(values).length === 0;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (problem || noValues) return;
    save.mutate();
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t("common.close")}>
        <form onSubmit={submit} noValidate className="flex flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{edit ? t("artifacts.props.editTitle", { name: edit.key }) : t("artifacts.props.addTitle")}</DialogTitle>
            <DialogDescription>{t("artifacts.props.dialogHint", { path: `${target.repo}/${target.path}` })}</DialogDescription>
          </DialogHeader>
          {edit ? null : (
            <Field data-invalid={touched && !!problem}>
              <FieldLabel htmlFor={`${id}-key`}>{t("artifacts.props.name")}</FieldLabel>
              <Input
                id={`${id}-key`}
                value={key}
                autoComplete="off"
                aria-invalid={touched && !!problem}
                aria-describedby={touched && problem ? `${id}-key-err` : undefined}
                onChange={(e) => setKey(e.target.value)}
              />
              {touched && problem ? (
                <FieldError id={`${id}-key-err`}>{t(problem === "required" ? "artifacts.props.nameRequired" : "artifacts.props.nameInvalid")}</FieldError>
              ) : null}
            </Field>
          )}
          <Field data-invalid={touched && noValues}>
            <FieldLabel htmlFor={`${id}-values`}>{t("artifacts.props.values")}</FieldLabel>
            <Input
              id={`${id}-values`}
              value={values}
              autoComplete="off"
              aria-invalid={touched && noValues}
              aria-describedby={`${id}-values-hint${touched && noValues ? ` ${id}-values-err` : ""}`}
              onChange={(e) => setValues(e.target.value)}
            />
            <FieldDescription id={`${id}-values-hint`}>{t("artifacts.props.valuesHint")}</FieldDescription>
            {touched && noValues ? <FieldError id={`${id}-values-err`}>{t("artifacts.props.valuesRequired")}</FieldError> : null}
          </Field>
          {target.isFolder ? <RecursiveSwitch checked={recursive} onChange={setRecursive} /> : null}
          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{errorText(save.error)}</AlertDescription>
            </Alert>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("artifacts.props.saving") : t("artifacts.props.save")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function DeleteDialog({
  target,
  row,
  onOpenChange,
  onDone,
}: {
  target: Target;
  row: PropertyRow;
  onOpenChange: (open: boolean) => void;
  onDone: (message: string) => void;
}) {
  const { t } = useI18n();
  const [recursive, setRecursive] = useState(false);
  const remove = useMutation({
    mutationFn: () => artifactory.deleteProperties(target.repo, target.path, [row.key], recursive),
    onSuccess: () => onDone(t("artifacts.props.deleted", { name: row.key })),
  });
  return (
    <AlertDialog open onOpenChange={onOpenChange}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("artifacts.props.deleteTitle", { name: row.key })}</AlertDialogTitle>
          <AlertDialogDescription>{t("artifacts.props.deleteHint", { path: `${target.repo}/${target.path}` })}</AlertDialogDescription>
        </AlertDialogHeader>
        {target.isFolder ? <RecursiveSwitch checked={recursive} onChange={setRecursive} /> : null}
        {remove.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{errorText(remove.error)}</AlertDescription>
          </Alert>
        ) : null}
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            disabled={remove.isPending}
            onClick={(e) => {
              // Stay open until the server answered, so an error can be shown.
              e.preventDefault();
              remove.mutate();
            }}
          >
            {t("artifacts.props.delete")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

type Open = { kind: "add" } | { kind: "edit"; row: PropertyRow } | { kind: "delete"; row: PropertyRow } | null;

/**
 * Properties tab: the item's properties, and (unless `readOnly`, e.g. on a
 * virtual repository) add, edit and delete, recursively for folders.
 */
export function PropertiesTab({
  repo,
  path,
  isFolder,
  readOnly,
}: {
  /** Repository that stores the item (`<remote>-cache` for remotes). */
  repo: string;
  path: string;
  isFolder: boolean;
  readOnly: boolean;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const props = useQuery(queries.properties(repo, path));
  const [open, setOpen] = useState<Open>(null);
  const [status, setStatus] = useState("");
  const target: Target = { repo, path, isFolder };

  const done = (message: string) => {
    setOpen(null);
    setStatus(message);
    // A recursive change also touches the children: refresh every cached property list of this repository.
    void client.invalidateQueries({
      predicate: (q) => q.queryKey[0] === "storage" && q.queryKey[1] === repo && q.queryKey[3] === "properties",
    });
  };
  const close = (o: boolean) => {
    if (!o) setOpen(null);
  };

  const columns: ColumnDef<PropertyRow, unknown>[] = [
    {
      accessorKey: "key",
      header: t("artifacts.props.name"),
      cell: ({ row }) => <span className="font-mono">{row.original.key}</span>,
    },
    {
      id: "values",
      header: t("artifacts.props.values"),
      enableSorting: false,
      cell: ({ row }) => (
        <span className="flex flex-wrap gap-1">
          {row.original.values.map((v) => (
            <Badge key={v} variant="outline" className="font-mono">
              {v}
            </Badge>
          ))}
        </span>
      ),
    },
  ];
  if (!readOnly) {
    columns.push({
      id: "actions",
      header: () => <span className="sr-only">{t("artifacts.props.actions")}</span>,
      enableSorting: false,
      cell: ({ row }) => (
        <span className="flex justify-end gap-1">
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={t("artifacts.props.edit", { name: row.original.key })}
            title={t("artifacts.props.edit", { name: row.original.key })}
            onClick={() => setOpen({ kind: "edit", row: row.original })}
          >
            <Pencil aria-hidden="true" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={t("artifacts.props.deleteOne", { name: row.original.key })}
            title={t("artifacts.props.deleteOne", { name: row.original.key })}
            onClick={() => setOpen({ kind: "delete", row: row.original })}
          >
            <Trash2 aria-hidden="true" />
          </Button>
        </span>
      ),
    });
  }

  let body;
  if (props.isPending) body = <Loading />;
  else if (props.isError) body = <ErrorState error={props.error} onRetry={() => props.refetch()} />;
  else {
    body = (
      <DataTable
        columns={columns}
        data={propertyRows(props.data)}
        getRowId={(r) => r.key}
        emptyLabel={t("artifacts.props.empty")}
      />
    );
  }

  return (
    <section aria-label={t("artifacts.tab.properties")} className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-2">
        <p className="text-xs text-muted-foreground">
          {readOnly ? t("artifacts.props.readOnly") : t("artifacts.props.hint")}
        </p>
        {readOnly ? null : (
          <Button type="button" size="sm" onClick={() => setOpen({ kind: "add" })} disabled={!props.isSuccess}>
            <Plus aria-hidden="true" />
            {t("artifacts.props.add")}
          </Button>
        )}
      </div>
      <p role="status" className="text-xs text-muted-foreground">
        {status}
      </p>
      {body}
      {open?.kind === "add" ? <PropertyDialog target={target} open onOpenChange={close} onDone={done} /> : null}
      {open?.kind === "edit" ? (
        <PropertyDialog key={open.row.key} target={target} edit={open.row} open onOpenChange={close} onDone={done} />
      ) : null}
      {open?.kind === "delete" ? <DeleteDialog target={target} row={open.row} onOpenChange={close} onDone={done} /> : null}
    </section>
  );
}
