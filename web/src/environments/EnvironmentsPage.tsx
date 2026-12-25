/**
 * `/admin/environments` (task 6.4). With All projects in the scope: the
 * global environments (create, rename, delete). With one project: that
 * project's own environments (same actions, project calls) and the global
 * ones read-only. The page's project filter and the header selector share
 * `?project=`; name search in `?q=`.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Pencil, Plus, Trash2 } from "lucide-react";
import { useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import { DataTable, TagChip } from "@indentia/ui/ops/data";
import { PageHeading, SearchField } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { queries } from "../api";
import { useProjectScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { projectName } from "../projects/model";
import { DeleteEnvironmentDialog, EnvironmentDialog } from "./EnvironmentDialogs";
import { matchesEnvironment, ownEnvironments, rowsOf, type EnvironmentRow, type EnvironmentScope } from "./model";

type Editing = { scope: EnvironmentScope; name?: string };

export function EnvironmentsPage() {
  const { t } = useI18n();
  const [project, setProject] = useProjectScope();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const projectList = useQuery(queries.projects());
  const global = useQuery(queries.environments());
  const own = useQuery({ ...queries.environments(project), enabled: !!project });
  const globalNames = useMemo(() => global.data ?? [], [global.data]);
  const ownNames = useMemo(() => ownEnvironments(own.data ?? [], globalNames), [own.data, globalNames]);
  const [editing, setEditing] = useState<Editing>();
  const [deleting, setDeleting] = useState<Editing & { name: string }>();
  const [status, setStatus] = useState("");

  const setQuery = (value: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set("q", value);
        else p.delete("q");
        return p;
      },
      { replace: true },
    );

  // Only the list of the current scope is editable here.
  const editableScope: EnvironmentScope = project ? "project" : "global";
  const scopeProject = (scope: EnvironmentScope) => (scope === "project" ? project : undefined);

  const columns: ColumnDef<EnvironmentRow, unknown>[] = [
      { id: "position", accessorKey: "position", header: t("environments.col.position"), cell: ({ row }) => <span className="tabular-nums">{row.original.position}</span> },
      { id: "name", accessorKey: "name", header: t("environments.col.name"), cell: ({ row }) => <TagChip label={row.original.name} /> },
      {
        id: "scope",
        accessorKey: "scope",
        header: t("environments.col.scope"),
        cell: ({ row }) => (
          <Badge variant={row.original.scope === "project" ? "default" : "secondary"}>{t(`environments.scope.${row.original.scope}` as MessageKey)}</Badge>
        ),
      },
      {
        id: "actions",
        enableSorting: false,
        header: () => <span className="sr-only">{t("users.col.actions")}</span>,
        cell: ({ row }) =>
          row.original.scope === editableScope ? (
            <div className="flex justify-end gap-1">
              <Button
                type="button"
                variant="ghost"
                size="icon"
                aria-label={t("environments.action.rename", { name: row.original.name })}
                onClick={() => setEditing({ scope: row.original.scope, name: row.original.name })}
              >
                <Pencil aria-hidden="true" />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                aria-label={t("environments.action.delete", { name: row.original.name })}
                onClick={() => setDeleting({ scope: row.original.scope, name: row.original.name })}
              >
                <Trash2 aria-hidden="true" />
              </Button>
            </div>
          ) : (
            <span className="text-xs text-muted-foreground">{t("environments.readOnly")}</span>
          ),
      },
  ];

  const newButton = (
    <Button type="button" onClick={() => setEditing({ scope: editableScope })} disabled={editableScope === "project" && !own.isSuccess}>
      <Plus aria-hidden="true" />
      {t(project ? "environments.new.project" : "environments.new")}
    </Button>
  );

  function listOf(scope: EnvironmentScope, query: typeof global, names: string[]) {
    const label = scope === "project" ? t("environments.list.project", { project: project ?? "" }) : t("environments.list.global");
    let body;
    if (query.isPending) body = <Loading />;
    else if (query.isError) body = <ErrorState error={query.error} onRetry={() => void query.refetch()} />;
    else {
      const rows = rowsOf(names, scope);
      const shown = rows.filter((r) => matchesEnvironment(r, q));
      if (rows.length === 0) {
        body = (
          <Empty className="border">
            <EmptyHeader>
              <EmptyTitle>{t(`environments.empty.${scope}` as MessageKey)}</EmptyTitle>
              <EmptyDescription>{t(`environments.empty.${scope}.hint` as MessageKey)}</EmptyDescription>
            </EmptyHeader>
            {scope === editableScope ? <EmptyContent>{newButton}</EmptyContent> : null}
          </Empty>
        );
      } else if (shown.length === 0) {
        body = (
          <Empty className="border">
            <EmptyHeader>
              <EmptyTitle>{t("environments.noMatch.title")}</EmptyTitle>
              <EmptyDescription>{t("environments.noMatch.description", { q: q.trim() })}</EmptyDescription>
            </EmptyHeader>
            <EmptyContent>
              <Button variant="outline" size="sm" onClick={() => setQuery("")}>
                {t("environments.search.clear")}
              </Button>
            </EmptyContent>
          </Empty>
        );
      } else {
        body = (
          <DataTable columns={columns} data={shown} getRowId={(r) => `${r.scope}:${r.name}`} maxHeight="60vh" emptyLabel={t("environments.noMatch.title")} />
        );
      }
    }
    const headingId = `environments-${scope}-heading`;
    return (
      <section aria-labelledby={headingId} className="flex flex-col gap-2">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <h2 id={headingId} className="text-lg font-semibold">
            {label}
          </h2>
          {query.isSuccess ? (
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {t("environments.count", { total: names.length })}
            </span>
          ) : null}
        </div>
        <p className="text-sm text-muted-foreground">
          {scope === "global" ? t(project ? "environments.global.readOnlyHint" : "environments.global.hint") : t("environments.project.hint", { project: project ?? "" })}
        </p>
        {body}
      </section>
    );
  }

  const known = projectList.data ?? [];
  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("environments.title")} description={t("environments.description")} actions={newButton} />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      <div className="flex flex-wrap items-end gap-3">
        <Field className="w-64">
          <FieldLabel htmlFor="environments-project">{t("environments.filter.project")}</FieldLabel>
          <NativeSelect
            id="environments-project"
            className="w-full"
            value={project ?? ""}
            disabled={projectList.isPending}
            onChange={(e) => {
              setStatus("");
              setProject(e.target.value || undefined);
            }}
          >
            <NativeSelectOption value="">{t("scope.all")}</NativeSelectOption>
            {project && !known.some((p) => p.project_key === project) ? <NativeSelectOption value={project}>{project}</NativeSelectOption> : null}
            {known.map((p) => (
              <NativeSelectOption key={p.project_key} value={p.project_key}>
                {projectName(p)} ({p.project_key})
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </Field>
        <SearchField
          id="environments-q"
          label={t("environments.search")}
          placeholder={t("environments.search.placeholder")}
          value={q}
          onChange={(e) => setQuery(e.target.value)}
          className="min-w-64 flex-1"
        />
      </div>
      {projectList.isError ? (
        <Alert role="alert">
          <AlertDescription className="flex flex-wrap items-center gap-2">
            {t("environments.projects.error")}
            <Button variant="outline" size="sm" onClick={() => void projectList.refetch()}>
              {t("common.retry")}
            </Button>
          </AlertDescription>
        </Alert>
      ) : null}
      {project ? listOf("project", own, ownNames) : null}
      {listOf("global", global, globalNames)}
      {editing ? (
        <EnvironmentDialog
          project={scopeProject(editing.scope)}
          current={editing.name}
          existing={[...globalNames, ...ownNames]}
          onClose={() => setEditing(undefined)}
          onSaved={setStatus}
        />
      ) : null}
      {deleting ? (
        <DeleteEnvironmentDialog
          project={scopeProject(deleting.scope)}
          name={deleting.name}
          onClose={() => setDeleting(undefined)}
          onDeleted={(message) => {
            setStatus(message);
            setDeleting(undefined);
          }}
        />
      ) : null}
    </section>
  );
}
