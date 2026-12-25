/**
 * `/admin/settings/property-sets` (task 3.8): the property sets of the system
 * configuration with their properties, and removing a set.
 * `/admin/settings/property-sets/new` and `/…/:name` edit one set: its name,
 * whether it is offered in the properties editor, and its properties with a
 * type (any value, single select, multi select) and allowed values.
 */
import type { ColumnDef } from "@tanstack/react-table";
import { ListPlus, Pencil, Plus, Trash2 } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { Link, useLocation, useNavigate, useParams, useSearchParams } from "react-router";
import { DataTable, FilterBar } from "@indentia/ui/ops/data";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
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
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import type { PropertyDefinition, PropertySet } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField, TextField } from "../repositories/fields";
import {
  kindOf,
  NAME_PROBLEM_KEYS,
  nameProblem,
  PROPERTY_KINDS,
  propertyInvalid,
  propertyProblems,
  propertySetPatch,
  removePropertySetPatch,
  withKind,
  type PropertyKind,
} from "./configModel";
import { message, StatusLine } from "./shared";
import { useConfigPatch, useConfigSections } from "./useConfig";

const LIST = "/admin/settings/property-sets";
const KIND_KEYS: Record<PropertyKind, MessageKey> = { any: "propsets.kind.any", single: "propsets.kind.single", multi: "propsets.kind.multi" };

function Values({ p }: { p: PropertyDefinition }) {
  const { t } = useI18n();
  if (!p.closedPredefinedValues) return <span className="text-muted-foreground">{t("propsets.anyValue")}</span>;
  return (
    <ul className="flex flex-wrap gap-1" aria-label={t("propsets.values.of", { name: p.name })}>
      {p.predefinedValues.map((v) => (
        <li key={v.value}>
          <Badge variant={v.defaultValue ? "default" : "outline"}>
            {v.value}
            {v.defaultValue ? <span className="sr-only"> ({t("propsets.default")})</span> : null}
          </Badge>
        </li>
      ))}
    </ul>
  );
}

export function PropertySetsPage() {
  const { t } = useI18n();
  const config = useConfigSections();
  const location = useLocation();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const [removing, setRemoving] = useState<string>();
  const [done, setDone] = useState(() => (location.state as { done?: string } | null)?.done ?? "");
  const remove = useConfigPatch((name: string) => removePropertySetPatch(name), (name) => {
    setDone(t("propsets.removed", { name }));
    setRemoving(undefined);
  });

  const sets = useMemo(() => config.data?.propertySets ?? [], [config.data]);
  const shown = sets
    .filter((s) => !q || [s.name, ...s.properties.map((p) => p.name)].some((n) => n.toLowerCase().includes(q.toLowerCase())))
    .sort((a, b) => a.name.localeCompare(b.name));

  const { reset: resetRemove } = remove;
  const columns = useMemo<ColumnDef<PropertySet, unknown>[]>(
    () => [
      {
        id: "name",
        accessorKey: "name",
        header: t("propsets.col.name"),
        cell: ({ row }) => (
          <Link className="font-medium underline-offset-4 hover:underline" to={`${LIST}/${encodeURIComponent(row.original.name)}`}>
            {row.original.name}
          </Link>
        ),
      },
      {
        id: "visible",
        accessorFn: (s) => (s.visible ? 1 : 0),
        header: t("propsets.col.visible"),
        cell: ({ row }) => (
          <StatusBadge variant={row.original.visible ? "success" : "neutral"}>{t(row.original.visible ? "propsets.visible" : "propsets.hidden")}</StatusBadge>
        ),
      },
      {
        id: "properties",
        accessorFn: (s) => s.properties.length,
        header: t("propsets.col.properties"),
        cell: ({ row }) =>
          row.original.properties.length === 0 ? (
            <span className="text-muted-foreground">{t("propsets.noProperties")}</span>
          ) : (
            <ul className="flex flex-col gap-1 text-sm">
              {row.original.properties.map((p) => (
                <li key={p.name}>
                  <span className="font-medium">{p.name}</span> <span className="text-muted-foreground">· {t(KIND_KEYS[kindOf(p)])}</span>
                </li>
              ))}
            </ul>
          ),
      },
      {
        id: "actions",
        header: t("propsets.col.actions"),
        enableSorting: false,
        meta: { align: "right" },
        cell: ({ row }) => (
          <div className="flex justify-end gap-1">
            <Button asChild variant="ghost" size="sm">
              <Link to={`${LIST}/${encodeURIComponent(row.original.name)}`} aria-label={t("propsets.edit.label", { name: row.original.name })}>
                <Pencil aria-hidden="true" />
                {t("propsets.edit")}
              </Link>
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              aria-label={t("propsets.remove.label", { name: row.original.name })}
              onClick={() => {
                resetRemove();
                setRemoving(row.original.name);
              }}
            >
              <Trash2 aria-hidden="true" />
              {t("propsets.remove")}
            </Button>
          </div>
        ),
      },
    ],
    [t, resetRemove, setRemoving],
  );

  let body;
  if (config.isPending) body = <Loading />;
  else if (config.isError) body = <ErrorState error={config.error} onRetry={() => void config.refetch()} />;
  else if (sets.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("propsets.empty")}</EmptyTitle>
          <EmptyDescription>{t("propsets.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button asChild>
            <Link to={`${LIST}/new`}>
              <Plus aria-hidden="true" />
              {t("propsets.new")}
            </Link>
          </Button>
        </EmptyContent>
      </Empty>
    );
  else
    body = (
      <>
        <FilterBar
          searchValue={q}
          onSearchChange={(s) =>
            setParams(
              (prev) => {
                const p = new URLSearchParams(prev);
                if (s) p.set("q", s);
                else p.delete("q");
                return p;
              },
              { replace: true },
            )
          }
          searchPlaceholder={t("propsets.filter")}
          viewToggle={
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {t("settings.count", { shown: shown.length, total: sets.length })}
            </span>
          }
        />
        <DataTable columns={columns} data={shown} getRowId={(s) => s.name} emptyLabel={t("settings.noMatch")} />
      </>
    );

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("propsets.title")}
        description={t("propsets.description")}
        actions={
          config.isSuccess ? (
            <Button asChild>
              <Link to={`${LIST}/new`}>
                <Plus aria-hidden="true" />
                {t("propsets.new")}
              </Link>
            </Button>
          ) : null
        }
      />
      <StatusLine text={done} />
      {body}
      <AlertDialog open={removing !== undefined} onOpenChange={(o) => !o && setRemoving(undefined)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("propsets.remove.title", { name: removing ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("propsets.remove.description")}</AlertDialogDescription>
          </AlertDialogHeader>
          {remove.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(remove.error)}</AlertDescription>
            </Alert>
          ) : null}
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={remove.isPending}
              onClick={(e) => {
                e.preventDefault();
                if (removing && !remove.isPending) remove.mutate(removing);
              }}
            >
              {t("propsets.remove")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

const EMPTY_SET: PropertySet = { name: "", visible: true, properties: [] };
const EMPTY_PROPERTY: PropertyDefinition = { name: "", closedPredefinedValues: true, multipleChoice: false, predefinedValues: [] };

/** `/admin/settings/property-sets/new` and `/admin/settings/property-sets/:name`. */
export function PropertySetEditorPage() {
  const { t } = useI18n();
  const { name } = useParams();
  const config = useConfigSections();
  const stored = name ? config.data?.propertySets.find((s) => s.name === name) : undefined;

  let body;
  if (config.isPending) body = <Loading />;
  else if (config.isError) body = <ErrorState error={config.error} onRetry={() => void config.refetch()} />;
  else if (name && !stored)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("propsets.notFound", { name })}</EmptyTitle>
          <EmptyDescription>{t("propsets.notFound.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button asChild variant="outline">
            <Link to={LIST}>{t("propsets.back")}</Link>
          </Button>
        </EmptyContent>
      </Empty>
    );
  else
    body = (
      <SetForm
        key={name ?? "new"}
        stored={stored}
        others={(config.data?.propertySets ?? []).map((s) => s.name).filter((n) => n !== name)}
      />
    );

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={name ? t("propsets.editTitle", { name }) : t("propsets.newTitle")}
        description={t("propsets.editor.description")}
        actions={
          <Button asChild variant="outline">
            <Link to={LIST}>{t("propsets.back")}</Link>
          </Button>
        }
      />
      {body}
    </section>
  );
}

type PropertyEditing = { index?: number; property: PropertyDefinition };

function SetForm({ stored, others }: { stored?: PropertySet; others: string[] }) {
  const { t } = useI18n();
  const id = useId();
  const navigate = useNavigate();
  const [draft, setDraft] = useState<PropertySet>(() => structuredClone(stored ?? EMPTY_SET));
  const [touched, setTouched] = useState(false);
  const [editing, setEditing] = useState<PropertyEditing>();
  const [removing, setRemoving] = useState<number>();
  const [done, setDone] = useState("");
  const problem = nameProblem(draft.name, others);

  const save = useConfigPatch(
    (s: PropertySet) => propertySetPatch(s, stored),
    (s) => navigate(LIST, { state: { done: t(stored ? "propsets.saved" : "propsets.created", { name: s.name }) } }),
  );

  const columns = useMemo<ColumnDef<PropertyDefinition & { index: number }, unknown>[]>(
    () => [
      { id: "name", accessorKey: "name", header: t("propsets.prop.col.name"), cell: ({ row }) => <span className="font-medium">{row.original.name}</span> },
      { id: "kind", accessorFn: (p) => kindOf(p), header: t("propsets.prop.col.kind"), cell: ({ row }) => t(KIND_KEYS[kindOf(row.original)]) },
      { id: "values", header: t("propsets.prop.col.values"), enableSorting: false, cell: ({ row }) => <Values p={row.original} /> },
      {
        id: "actions",
        header: t("propsets.col.actions"),
        enableSorting: false,
        meta: { align: "right" },
        cell: ({ row }) => (
          <div className="flex justify-end gap-1">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              aria-label={t("propsets.prop.edit.label", { name: row.original.name })}
              onClick={() => setEditing({ index: row.original.index, property: row.original })}
            >
              <Pencil aria-hidden="true" />
              {t("propsets.edit")}
            </Button>
            <Button type="button" variant="ghost" size="sm" aria-label={t("propsets.prop.remove.label", { name: row.original.name })} onClick={() => setRemoving(row.original.index)}>
              <Trash2 aria-hidden="true" />
              {t("propsets.remove")}
            </Button>
          </div>
        ),
      },
    ],
    [t],
  );

  const rows = draft.properties.map((p, index) => ({ ...p, index }));
  const nameError = problem && (touched || draft.name !== "") ? t(NAME_PROBLEM_KEYS[problem]) : undefined;

  return (
    <form
      noValidate
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        setTouched(true);
        if (!problem && !save.isPending) save.mutate({ ...draft, name: draft.name.trim() });
      }}
    >
      <FormSectionCard title={t("propsets.section.general")}>
        <div className="flex flex-col gap-4">
          <TextField id={`${id}-name`} label={t("propsets.field.name")} value={draft.name} onChange={(v) => setDraft((d) => ({ ...d, name: v }))} error={nameError} hint={t("settings.name.hint")} autoComplete="off" />
          <SwitchField
            id={`${id}-visible`}
            label={t("propsets.field.visible")}
            hint={t("propsets.field.visible.hint")}
            checked={draft.visible}
            onChange={(v) => setDraft((d) => ({ ...d, visible: v }))}
          />
        </div>
      </FormSectionCard>
      <FormSectionCard
        title={t("propsets.section.properties")}
        description={t("propsets.section.properties.hint")}
        learnMore={
          <Button type="button" variant="outline" size="sm" onClick={() => setEditing({ property: EMPTY_PROPERTY })}>
            <ListPlus aria-hidden="true" />
            {t("propsets.prop.add")}
          </Button>
        }
      >
        <StatusLine text={done} />
        {rows.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("propsets.noProperties")}</p>
        ) : (
          <DataTable columns={columns} data={rows} getRowId={(p) => String(p.index)} emptyLabel={t("propsets.noProperties")} />
        )}
      </FormSectionCard>
      {save.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(save.error)}</AlertDescription>
        </Alert>
      ) : null}
      {touched && problem ? (
        <p role="alert" className="text-sm text-destructive">
          {t("settings.fixErrors")}
        </p>
      ) : null}
      <div className="flex justify-end gap-2">
        <Button asChild variant="ghost">
          <Link to={LIST}>{t("common.cancel")}</Link>
        </Button>
        <Button type="submit" disabled={save.isPending}>
          {save.isPending ? t("settings.saving") : t(stored ? "settings.save" : "propsets.create")}
        </Button>
      </div>

      {editing ? (
        <PropertyDialog
          editing={editing}
          others={draft.properties.filter((_p, i) => i !== editing.index).map((p) => p.name)}
          onDone={(p) => {
            setDraft((d) => {
              const properties = [...d.properties];
              if (editing.index === undefined) properties.push(p);
              else properties[editing.index] = p;
              return { ...d, properties };
            });
            setDone(t(editing.index === undefined ? "propsets.prop.added" : "propsets.prop.changed", { name: p.name }));
            setEditing(undefined);
          }}
          onClose={() => setEditing(undefined)}
        />
      ) : null}
      <AlertDialog open={removing !== undefined} onOpenChange={(o) => !o && setRemoving(undefined)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("propsets.prop.remove.title", { name: removing !== undefined ? (draft.properties[removing]?.name ?? "") : "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("propsets.prop.remove.description")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                if (removing === undefined) return;
                const gone = draft.properties[removing]?.name ?? "";
                setDraft((d) => ({ ...d, properties: d.properties.filter((_p, i) => i !== removing) }));
                setDone(t("propsets.prop.removed", { name: gone }));
              }}
            >
              {t("propsets.remove")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </form>
  );
}

const VALUE_KEYS = { required: "propsets.values.required", duplicate: "propsets.values.duplicate", blank: "propsets.values.blank" } as const;

function PropertyDialog({
  editing,
  others,
  onDone,
  onClose,
}: {
  editing: PropertyEditing;
  others: string[];
  onDone: (p: PropertyDefinition) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const [draft, setDraft] = useState<PropertyDefinition>(() => structuredClone(editing.property));
  const [touched, setTouched] = useState(false);
  const [newValue, setNewValue] = useState("");
  const kind = kindOf(draft);
  const problems = propertyProblems(draft, others);
  const nameError = problems.name && (touched || draft.name !== "") ? t(NAME_PROBLEM_KEYS[problems.name]) : undefined;
  const valuesError = problems.values && (touched || problems.values !== "required") ? t(VALUE_KEYS[problems.values]) : problems.defaults ? t("propsets.defaults.tooMany") : undefined;
  const addValue = () => {
    const v = newValue.trim();
    if (!v) return;
    setDraft((d) => ({ ...d, predefinedValues: [...d.predefinedValues, { value: v, defaultValue: false }] }));
    setNewValue("");
  };
  const setValue = (i: number, patch: Partial<{ value: string; defaultValue: boolean }>) =>
    setDraft((d) => ({
      ...d,
      predefinedValues: d.predefinedValues.map((v, j) => {
        if (j === i) return { ...v, ...patch };
        // Choosing a default of a single select clears the other one.
        if (patch.defaultValue && kind === "single") return { ...v, defaultValue: false };
        return v;
      }),
    }));

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-xl">
        <form
          noValidate
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            // The dialog renders inside the set's form (through the portal's React tree).
            e.preventDefault();
            e.stopPropagation();
            setTouched(true);
            if (!propertyInvalid(problems)) onDone({ ...draft, name: draft.name.trim(), predefinedValues: kind === "any" ? [] : draft.predefinedValues.map((v) => ({ ...v, value: v.value.trim() })) });
          }}
        >
          <DialogHeader>
            <DialogTitle>{editing.index === undefined ? t("propsets.prop.dialog.add") : t("propsets.prop.dialog.edit", { name: editing.property.name })}</DialogTitle>
            <DialogDescription>{t("propsets.prop.dialog.description")}</DialogDescription>
          </DialogHeader>
          <TextField id={`${id}-name`} label={t("propsets.prop.field.name")} value={draft.name} onChange={(v) => setDraft((d) => ({ ...d, name: v }))} error={nameError} hint={t("settings.name.hint")} autoComplete="off" />
          <Field>
            <FieldLabel htmlFor={`${id}-kind`}>{t("propsets.prop.field.kind")}</FieldLabel>
            <NativeSelect id={`${id}-kind`} value={kind} aria-describedby={`${id}-kind-hint`} onChange={(e) => setDraft((d) => withKind(d, e.target.value as PropertyKind))}>
              {PROPERTY_KINDS.map((k) => (
                <NativeSelectOption key={k} value={k}>
                  {t(KIND_KEYS[k])}
                </NativeSelectOption>
              ))}
            </NativeSelect>
            <FieldDescription id={`${id}-kind-hint`}>{t(`propsets.kind.${kind}.hint`)}</FieldDescription>
          </Field>
          {kind === "any" ? null : (
            <fieldset className="flex flex-col gap-2" aria-describedby={valuesError ? `${id}-values-err` : undefined}>
              <legend className="mb-1 text-sm font-medium">{t("propsets.values")}</legend>
              {draft.predefinedValues.length === 0 ? <p className="text-sm text-muted-foreground">{t("propsets.values.none")}</p> : null}
              <ul className="flex flex-col gap-2">
                {draft.predefinedValues.map((v, i) => (
                  <li key={i} className="flex items-center gap-2">
                    <Input
                      aria-label={t("propsets.value.label", { n: i + 1 })}
                      value={v.value}
                      className="flex-1"
                      autoComplete="off"
                      onChange={(e) => setValue(i, { value: e.target.value })}
                    />
                    <label className="flex items-center gap-1.5 text-sm">
                      <Checkbox checked={v.defaultValue} onCheckedChange={(c) => setValue(i, { defaultValue: c === true })} aria-label={t("propsets.value.default", { value: v.value || String(i + 1) })} />
                      <span aria-hidden="true">{t("propsets.default")}</span>
                    </label>
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      aria-label={t("propsets.value.remove", { value: v.value || String(i + 1) })}
                      onClick={() => setDraft((d) => ({ ...d, predefinedValues: d.predefinedValues.filter((_x, j) => j !== i) }))}
                    >
                      <Trash2 aria-hidden="true" />
                    </Button>
                  </li>
                ))}
              </ul>
              <div className="flex items-end gap-2">
                <Field className="flex-1">
                  <FieldLabel htmlFor={`${id}-add`}>{t("propsets.value.new")}</FieldLabel>
                  <Input
                    id={`${id}-add`}
                    value={newValue}
                    autoComplete="off"
                    onChange={(e) => setNewValue(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        addValue();
                      }
                    }}
                  />
                </Field>
                <Button type="button" variant="outline" disabled={!newValue.trim()} onClick={addValue}>
                  <Plus aria-hidden="true" />
                  {t("propsets.value.add")}
                </Button>
              </div>
              {valuesError ? <FieldError id={`${id}-values-err`}>{valuesError}</FieldError> : null}
            </fieldset>
          )}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit">{t(editing.index === undefined ? "propsets.prop.dialog.addButton" : "propsets.prop.dialog.apply")}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
