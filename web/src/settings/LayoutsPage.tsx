/**
 * `/admin/settings/layouts` (task 3.8): the repository layouts of the system
 * configuration. List with a text filter; create, edit, duplicate and remove
 * (built-in layouts can be changed, not removed); the editor tests the draft
 * layout against a path and shows the tokens it reads from it.
 */
import type { ColumnDef } from "@tanstack/react-table";
import { Copy, FlaskConical, Pencil, Plus, Trash2 } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import { DataTable, FilterBar } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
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
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import type { RepoLayout } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { SwitchField, TextField } from "../repositories/fields";
import {
  copyName,
  hasProblems,
  isBuiltInLayout,
  layoutPatch,
  layoutProblems,
  NAME_PROBLEM_KEYS,
  NEW_LAYOUT,
  orderedTokens,
  PATTERN_PROBLEM_KEYS,
  removeLayoutPatch,
  testLayout,
  type LayoutTestResult,
  type PatternProblem,
} from "./configModel";
import { useConfigPatch, useConfigSections } from "./useConfig";
import { message, StatusLine } from "./shared";

/** `previous`: the stored name of the edited layout; `from`: the layout a duplicate copies. */
type Editing = { layout: RepoLayout; previous?: string; from?: string; mode: "new" | "edit" | "duplicate" };

export function LayoutsPage() {
  const { t } = useI18n();
  const config = useConfigSections();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const [editing, setEditing] = useState<Editing>();
  const [removing, setRemoving] = useState<string>();
  const [done, setDone] = useState("");

  const remove = useConfigPatch((name: string) => removeLayoutPatch(name), (name) => {
    setDone(t("layouts.removed", { name }));
    setRemoving(undefined);
  });

  const layouts = useMemo(() => config.data?.layouts ?? [], [config.data]);
  const names = layouts.map((l) => l.name);
  const shown = layouts
    .filter((l) => !q || `${l.name} ${l.artifactPathPattern}`.toLowerCase().includes(q.toLowerCase()))
    .sort((a, b) => a.name.localeCompare(b.name));

  const { reset: resetRemove } = remove;
  const columns = useMemo<ColumnDef<RepoLayout, unknown>[]>(
    () => [
      {
        id: "name",
        accessorKey: "name",
        header: t("layouts.col.name"),
        cell: ({ row }) => (
          <div className="flex flex-col items-start gap-1">
            <span className="font-medium">{row.original.name}</span>
            <StatusBadge variant={isBuiltInLayout(row.original.name) ? "neutral" : "info"}>
              {t(isBuiltInLayout(row.original.name) ? "layouts.builtIn" : "layouts.custom")}
            </StatusBadge>
          </div>
        ),
      },
      {
        id: "pattern",
        accessorKey: "artifactPathPattern",
        header: t("layouts.col.pattern"),
        cell: ({ row }) => (
          <div className="flex flex-col gap-1">
            <code className="font-mono text-xs break-all">{row.original.artifactPathPattern}</code>
            {row.original.distinctiveDescriptorPathPattern ? (
              <span className="font-mono text-xs break-all text-muted-foreground">
                {t("layouts.descriptorShort")}: {row.original.descriptorPathPattern}
              </span>
            ) : null}
          </div>
        ),
      },
      {
        id: "integration",
        accessorFn: (l) => l.fileIntegrationRevisionRegExp,
        header: t("layouts.col.integration"),
        enableSorting: false,
        cell: ({ row }) => (
          <dl className="grid grid-cols-[auto_1fr] gap-x-2 text-xs">
            <dt className="text-muted-foreground">{t("layouts.folderShort")}</dt>
            <dd className="font-mono break-all">{row.original.folderIntegrationRevisionRegExp || "—"}</dd>
            <dt className="text-muted-foreground">{t("layouts.fileShort")}</dt>
            <dd className="font-mono break-all">{row.original.fileIntegrationRevisionRegExp || "—"}</dd>
          </dl>
        ),
      },
      {
        id: "actions",
        header: t("layouts.col.actions"),
        enableSorting: false,
        meta: { align: "right" },
        cell: ({ row }) => {
          const l = row.original;
          return (
            <div className="flex justify-end gap-1">
              <Button type="button" variant="ghost" size="sm" aria-label={t("layouts.edit.label", { name: l.name })} onClick={() => setEditing({ layout: l, previous: l.name, mode: "edit" })}>
                <Pencil aria-hidden="true" />
                {t("layouts.edit")}
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                aria-label={t("layouts.duplicate.label", { name: l.name })}
                onClick={() => setEditing({ layout: { ...l, name: copyName(l.name, layouts.map((x) => x.name)) }, from: l.name, mode: "duplicate" })}
              >
                <Copy aria-hidden="true" />
                {t("layouts.duplicate")}
              </Button>
              {isBuiltInLayout(l.name) ? null : (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  aria-label={t("layouts.remove.label", { name: l.name })}
                  onClick={() => {
                    resetRemove();
                    setRemoving(l.name);
                  }}
                >
                  <Trash2 aria-hidden="true" />
                  {t("layouts.remove")}
                </Button>
              )}
            </div>
          );
        },
      },
    ],
    [t, layouts, resetRemove, setEditing, setRemoving],
  );

  let body;
  if (config.isPending) body = <Loading />;
  else if (config.isError) body = <ErrorState error={config.error} onRetry={() => void config.refetch()} />;
  else if (layouts.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("layouts.empty")}</EmptyTitle>
          <EmptyDescription>{t("layouts.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button type="button" onClick={() => setEditing({ layout: NEW_LAYOUT, mode: "new" })}>
            <Plus aria-hidden="true" />
            {t("layouts.new")}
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
          searchPlaceholder={t("layouts.filter")}
          viewToggle={
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {t("settings.count", { shown: shown.length, total: layouts.length })}
            </span>
          }
        />
        <DataTable columns={columns} data={shown} getRowId={(l) => l.name} emptyLabel={t("settings.noMatch")} />
      </>
    );

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("layouts.title")}
        description={t("layouts.description")}
        actions={
          config.isSuccess ? (
            <Button type="button" onClick={() => setEditing({ layout: NEW_LAYOUT, mode: "new" })}>
              <Plus aria-hidden="true" />
              {t("layouts.new")}
            </Button>
          ) : null
        }
      />
      <StatusLine text={done} />
      {body}
      {editing ? (
        <LayoutDialog
          editing={editing}
          others={names.filter((n) => n !== editing.previous)}
          onSaved={(name) => setDone(t(editing.mode === "edit" ? "layouts.saved" : "layouts.created", { name }))}
          onClose={() => setEditing(undefined)}
        />
      ) : null}
      <AlertDialog open={removing !== undefined} onOpenChange={(o) => !o && setRemoving(undefined)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("layouts.remove.title", { name: removing ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("layouts.remove.description")}</AlertDialogDescription>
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
                // Keep the dialog open until the server answers, so a refusal can be shown in it.
                e.preventDefault();
                if (removing && !remove.isPending) remove.mutate(removing);
              }}
            >
              {t("layouts.remove")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

function LayoutDialog({ editing, others, onSaved, onClose }: { editing: Editing; others: string[]; onSaved: (name: string) => void; onClose: () => void }) {
  const { t } = useI18n();
  const id = useId();
  const [draft, setDraft] = useState<RepoLayout>(editing.layout);
  const [touched, setTouched] = useState(false);
  const [testPath, setTestPath] = useState("");
  const [tested, setTested] = useState<{ path: string; result: LayoutTestResult }>();
  const set = (p: Partial<RepoLayout>) => setDraft((d) => ({ ...d, ...p }));
  const problems = layoutProblems(draft, others);
  const builtIn = editing.mode === "edit" && isBuiltInLayout(editing.layout.name);

  const save = useConfigPatch(
    (l: RepoLayout) => layoutPatch(l, editing.previous),
    (l) => {
      onSaved(l.name.trim());
      onClose();
    },
  );

  const title = editing.mode === "new" ? "layouts.dialog.new" : editing.mode === "duplicate" ? "layouts.dialog.duplicate" : "layouts.dialog.edit";
  const nameError = problems.name && (touched || draft.name !== "") ? t(NAME_PROBLEM_KEYS[problems.name]) : undefined;
  const patternError = (p: PatternProblem | undefined) => (p && touched ? t(PATTERN_PROBLEM_KEYS[p]) : undefined);

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
        <form
          noValidate
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            setTouched(true);
            if (!hasProblems(problems) && !save.isPending) save.mutate({ ...draft, name: draft.name.trim() });
          }}
        >
          <DialogHeader>
            <DialogTitle>{t(title, { name: editing.from ?? editing.layout.name })}</DialogTitle>
            <DialogDescription>{t("layouts.dialog.description")}</DialogDescription>
          </DialogHeader>
          <TextField
            id={`${id}-name`}
            label={t("layouts.field.name")}
            value={draft.name}
            onChange={(v) => set({ name: v })}
            error={nameError}
            hint={builtIn ? t("layouts.field.name.builtIn") : t("settings.name.hint")}
            autoComplete="off"
            readOnly={builtIn}
          />
          <PatternField
            id={`${id}-artifact`}
            label={t("layouts.field.artifact")}
            value={draft.artifactPathPattern}
            onChange={(v) => set({ artifactPathPattern: v })}
            error={patternError(problems.artifact)}
            hint={t("layouts.field.artifact.hint")}
          />
          <SwitchField
            id={`${id}-distinct`}
            label={t("layouts.field.distinct")}
            hint={t("layouts.field.distinct.hint")}
            checked={draft.distinctiveDescriptorPathPattern}
            onChange={(v) => set({ distinctiveDescriptorPathPattern: v })}
          />
          {draft.distinctiveDescriptorPathPattern ? (
            <PatternField
              id={`${id}-descriptor`}
              label={t("layouts.field.descriptor")}
              value={draft.descriptorPathPattern}
              onChange={(v) => set({ descriptorPathPattern: v })}
              error={patternError(problems.descriptor)}
              hint={t("layouts.field.descriptor.hint")}
            />
          ) : null}
          <div className="grid gap-4 sm:grid-cols-2">
            <PatternField
              id={`${id}-folder`}
              label={t("layouts.field.folderRe")}
              value={draft.folderIntegrationRevisionRegExp}
              onChange={(v) => set({ folderIntegrationRevisionRegExp: v })}
              error={problems.folderRe ? t("layouts.regex.invalid") : undefined}
              hint={t("layouts.field.folderRe.hint")}
            />
            <PatternField
              id={`${id}-file`}
              label={t("layouts.field.fileRe")}
              value={draft.fileIntegrationRevisionRegExp}
              onChange={(v) => set({ fileIntegrationRevisionRegExp: v })}
              error={problems.fileRe ? t("layouts.regex.invalid") : undefined}
              hint={t("layouts.field.fileRe.hint")}
            />
          </div>

          <section aria-labelledby={`${id}-test-h`} className="flex flex-col gap-3 rounded-md border p-4">
            <h3 id={`${id}-test-h`} className="text-sm font-semibold">
              {t("layouts.test.title")}
            </h3>
            <div className="flex flex-col gap-2 sm:flex-row sm:items-end">
              <Field className="flex-1">
                <FieldLabel htmlFor={`${id}-path`}>{t("layouts.test.path")}</FieldLabel>
                <Input
                  id={`${id}-path`}
                  value={testPath}
                  className="font-mono"
                  autoComplete="off"
                  spellCheck={false}
                  placeholder="org/example/app/1.0/app-1.0.jar"
                  aria-describedby={`${id}-path-hint`}
                  onChange={(e) => setTestPath(e.target.value)}
                  onKeyDown={(e) => {
                    // Enter tests the path instead of saving the layout.
                    if (e.key === "Enter") {
                      e.preventDefault();
                      if (testPath.trim()) setTested({ path: testPath.trim(), result: testLayout(draft, testPath) });
                    }
                  }}
                />
                <FieldDescription id={`${id}-path-hint`}>{t("layouts.test.hint")}</FieldDescription>
              </Field>
              <Button
                type="button"
                variant="outline"
                disabled={!testPath.trim()}
                onClick={() => setTested({ path: testPath.trim(), result: testLayout(draft, testPath) })}
              >
                <FlaskConical aria-hidden="true" />
                {t("layouts.test.run")}
              </Button>
            </div>
            <div aria-live="polite">{tested ? <TestResult path={tested.path} result={tested.result} /> : null}</div>
          </section>

          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(save.error)}</AlertDescription>
            </Alert>
          ) : null}
          {touched && hasProblems(problems) ? (
            <p role="alert" className="text-sm text-destructive">
              {t("settings.fixErrors")}
            </p>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("settings.saving") : t(editing.mode === "edit" ? "settings.save" : "layouts.dialog.create")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function PatternField({ id, label, value, onChange, error, hint }: { id: string; label: string; value: string; onChange: (v: string) => void; error?: string; hint: string }) {
  return (
    <Field data-invalid={Boolean(error)}>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <Input
        id={id}
        value={value}
        className="font-mono"
        autoComplete="off"
        spellCheck={false}
        aria-invalid={error ? true : undefined}
        aria-describedby={error ? `${id}-err` : `${id}-hint`}
        onChange={(e) => onChange(e.target.value)}
      />
      {error ? <FieldError id={`${id}-err`}>{error}</FieldError> : <FieldDescription id={`${id}-hint`}>{hint}</FieldDescription>}
    </Field>
  );
}

function TestResult({ path, result }: { path: string; result: LayoutTestResult }) {
  const { t } = useI18n();
  if ("error" in result)
    return (
      <Alert variant="destructive" role="note">
        <AlertTitle>{t("layouts.test.error")}</AlertTitle>
        <AlertDescription>{t("layouts.test.error.hint")}</AlertDescription>
      </Alert>
    );
  if (result.matched === false)
    return (
      <Alert variant="destructive" role="note">
        <AlertTitle>{t("layouts.test.noMatch")}</AlertTitle>
        <AlertDescription className="font-mono break-all">{path}</AlertDescription>
      </Alert>
    );
  const rows = orderedTokens(result.tokens);
  return (
    <Alert role="note">
      <AlertTitle>{t(result.matched === "artifact" ? "layouts.test.matchArtifact" : "layouts.test.matchDescriptor")}</AlertTitle>
      <AlertDescription>
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
          {result.org && !result.tokens.org ? (
            <>
              <dt className="text-muted-foreground">org</dt>
              <dd className="font-mono break-all">{result.org}</dd>
            </>
          ) : null}
          {rows.map(([k, v]) => (
            <div key={k} className="contents">
              <dt className="text-muted-foreground">{k}</dt>
              <dd className="font-mono break-all">{v}</dd>
            </div>
          ))}
          <dt className="text-muted-foreground">{t("layouts.test.integration")}</dt>
          <dd>{t(result.integration ? "layouts.test.yes" : "layouts.test.no")}</dd>
        </dl>
      </AlertDescription>
    </Alert>
  );
}
