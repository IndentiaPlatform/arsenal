/**
 * `/admin/projects` with All projects selected (task 6.1): every project as a
 * list or as dashboard cards (`?view=dashboard`) with its repositories, storage
 * use against its quota and what its admins may do; partial search in `?q=`
 * and Create new. With one project chosen in the header scope the page opens
 * that project instead. The **Unassigned** tab (`/admin/projects/unassigned`,
 * task 6.3) lists repositories without a project.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { LayoutGrid, List, MoreHorizontal, Pencil, Plus, Trash2 } from "lucide-react";
import { useMemo, useState, type ReactNode } from "react";
import { Link, Navigate, useLocation, useNavigate, useSearchParams } from "react-router";
import { DataTable } from "@indentia/ui/ops/data";
import { PageHeading, SearchField } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@indentia/ui/primitives/dropdown-menu";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { ToggleGroup, ToggleGroupItem } from "@indentia/ui/primitives/toggle-group";
import { queries, type Project } from "../api";
import { useProjectScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { DeleteProjectDialog } from "./DeleteProjectDialog";
import { PRIVILEGE_KEYS } from "./labels";
import { matchesProject, privilegesOf, projectName, projectUsage, quotaOf, type ProjectRepositories } from "./model";
import { ProjectDialog } from "./ProjectDialog";
import { QuotaMeter } from "./QuotaMeter";
import { UnassignedRepositories } from "./UnassignedRepositories";

type View = "list" | "dashboard";
const dash = <span className="text-muted-foreground">—</span>;
export const projectPath = (key: string) => `/admin/projects/${encodeURIComponent(key)}`;

type Row = { project: Project; name: string; repoCount?: number; used?: number; quota?: number };

function rowsOf(list: Project[], usage: ProjectRepositories | undefined): Row[] {
  return list
    .map((p) => {
      const u = usage ? projectUsage(usage, p.project_key) : undefined;
      return { project: p, name: projectName(p), repoCount: u?.repos.length, used: u?.bytes, quota: quotaOf(p) };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}

export function ProjectsPage({ section }: { section?: "unassigned" }) {
  const [scope] = useProjectScope();
  const { search } = useLocation();
  // One project chosen in the header: show that project (the Unassigned tab belongs to no project).
  if (scope && !section) return <Navigate replace to={`${projectPath(scope)}${search}`} />;
  return <ProjectsList section={section} />;
}

function ProjectsList({ section }: { section?: "unassigned" }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const location = useLocation();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const view: View = params.get("view") === "dashboard" ? "dashboard" : "list";
  const tab = section ?? "projects";
  const list = useQuery(queries.projects());
  const usage = useQuery(queries.projectRepositories());
  const rows = useMemo(() => rowsOf(list.data ?? [], usage.data), [list.data, usage.data]);
  const shown = rows.filter((r) => matchesProject(r.project, q));

  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<Project>();
  const [deleting, setDeleting] = useState<Project>();
  // A delete on the project page comes back here with its result.
  const [status, setStatus] = useState(() => (location.state as { status?: string } | null)?.status ?? "");

  function setParam(name: string, value: string) {
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set(name, value);
        else p.delete(name);
        return p;
      },
      { replace: true },
    );
  }

  const rowMenu = (p: Project) => (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger asChild>
        <Button type="button" variant="ghost" size="icon" aria-label={t("users.actions", { name: projectName(p) })}>
          <MoreHorizontal aria-hidden="true" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuItem onSelect={() => navigate(projectPath(p.project_key))}>{t("projects.action.open")}</DropdownMenuItem>
        <DropdownMenuItem onSelect={() => setEditing(p)}>
          <Pencil aria-hidden="true" />
          {t("projects.action.edit")}
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(p)}>
          <Trash2 aria-hidden="true" />
          {t("users.action.delete")}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );

  const columns = useMemo<ColumnDef<Row, unknown>[]>(
    () => [
      {
        id: "name",
        accessorKey: "name",
        header: t("projects.col.name"),
        cell: ({ row }) => (
          <Link to={projectPath(row.original.project.project_key)} className="font-medium underline-offset-4 hover:underline">
            {row.original.name}
          </Link>
        ),
      },
      {
        id: "key",
        accessorFn: (r) => r.project.project_key,
        header: t("projects.col.key"),
        cell: ({ row }) => <span className="font-mono text-xs">{row.original.project.project_key}</span>,
      },
      {
        id: "description",
        accessorFn: (r) => r.project.description ?? "",
        header: t("projects.col.description"),
        cell: ({ row }) => <span className="whitespace-normal">{row.original.project.description || dash}</span>,
      },
      {
        id: "repositories",
        accessorFn: (r) => r.repoCount ?? -1,
        header: t("projects.col.repositories"),
        cell: ({ row }) => (row.original.repoCount === undefined ? dash : <span className="tabular-nums">{row.original.repoCount}</span>),
      },
      {
        id: "storage",
        accessorFn: (r) => (r.quota && r.used !== undefined ? r.used / r.quota : -1),
        header: t("projects.col.storage"),
        cell: ({ row }) => <QuotaMeter used={row.original.used} quota={row.original.quota} bar={false} />,
      },
      {
        id: "menu",
        enableSorting: false,
        header: () => <span className="sr-only">{t("users.col.actions")}</span>,
        cell: ({ row }) => rowMenu(row.original.project),
      },
    ],
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t],
  );

  const newButton = (
    <Button type="button" onClick={() => setCreating(true)}>
      <Plus aria-hidden="true" />
      {t("projects.new")}
    </Button>
  );

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (rows.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("projects.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("projects.empty.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{newButton}</EmptyContent>
      </Empty>
    );
  } else if (shown.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("projects.noMatch.title")}</EmptyTitle>
          <EmptyDescription>{t("projects.noMatch.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" size="sm" onClick={() => setParam("q", "")}>
            {t("projects.search.clear")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else if (view === "dashboard") {
    body = (
      <ul aria-label={t("projects.list")} className="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
        {shown.map((r) => (
          <li key={r.project.project_key}>
            <ProjectCard row={r} menu={rowMenu(r.project)} />
          </li>
        ))}
      </ul>
    );
  } else {
    body = (
      <section aria-label={t("projects.list")}>
        <DataTable columns={columns} data={shown} getRowId={(r) => r.project.project_key} maxHeight="70vh" emptyLabel={t("projects.noMatch.title")} />
      </section>
    );
  }

  return (
    <section className="flex flex-col gap-4">
      <PageHeading title={t("projects.title")} description={t("projects.description")} actions={newButton} />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      <Tabs
        value={tab}
        onValueChange={(next) => {
          // Only the header scope is carried over.
          const scope = params.get("project");
          navigate(`/admin/projects${next === "unassigned" ? "/unassigned" : ""}${scope ? `?project=${encodeURIComponent(scope)}` : ""}`, { replace: true });
        }}
      >
        <TabsList variant="line" aria-label={t("sharing.projectTabs")}>
          <TabsTrigger value="projects">{t("sharing.tab.projects")}</TabsTrigger>
          <TabsTrigger value="unassigned">{t("sharing.tab.unassigned")}</TabsTrigger>
        </TabsList>
        <TabsContent value="projects" className="flex flex-col gap-4 pt-4">
          {tab === "projects" ? (
            <>
              <div className="flex flex-wrap items-end gap-3">
                <SearchField
                  id="projects-q"
                  label={t("projects.search")}
                  placeholder={t("projects.search.placeholder")}
                  value={q}
                  onChange={(e) => setParam("q", e.target.value)}
                  className="min-w-64 flex-1"
                />
                <ToggleGroup
                  type="single"
                  variant="outline"
                  value={view}
                  onValueChange={(v) => (v ? setParam("view", v === "dashboard" ? v : "") : null)}
                  aria-label={t("projects.view")}
                >
                  <ToggleGroupItem value="list" aria-label={t("projects.view.list")}>
                    <List aria-hidden="true" />
                    <span className="hidden sm:inline">{t("projects.view.list")}</span>
                  </ToggleGroupItem>
                  <ToggleGroupItem value="dashboard" aria-label={t("projects.view.dashboard")}>
                    <LayoutGrid aria-hidden="true" />
                    <span className="hidden sm:inline">{t("projects.view.dashboard")}</span>
                  </ToggleGroupItem>
                </ToggleGroup>
                {list.isSuccess ? (
                  <span className="text-xs text-muted-foreground" aria-live="polite">
                    {q.trim() ? t("projects.count.filtered", { shown: shown.length, total: rows.length }) : t("projects.count", { total: rows.length })}
                  </span>
                ) : null}
              </div>
              {list.isSuccess && rows.length ? <UsageNotes usage={usage} /> : null}
              {body}
            </>
          ) : null}
        </TabsContent>
        <TabsContent value="unassigned" className="pt-4">
          {tab === "unassigned" ? <UnassignedRepositories onStatus={setStatus} /> : null}
        </TabsContent>
      </Tabs>
      {creating ? <ProjectDialog existing={list.data ?? []} onClose={() => setCreating(false)} onSaved={(message) => setStatus(message)} /> : null}
      {editing ? (
        <ProjectDialog project={editing} existing={list.data ?? []} onClose={() => setEditing(undefined)} onSaved={(message) => setStatus(message)} />
      ) : null}
      {deleting ? (
        <DeleteProjectDialog
          project={deleting}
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

/** Storage use comes from a second call: say when it is still loading, failed, or missed repositories. */
export function UsageNotes({ usage }: { usage: { isPending: boolean; isError: boolean; data?: ProjectRepositories; refetch: () => unknown } }) {
  const { t } = useI18n();
  if (usage.isPending) {
    return (
      <p role="status" className="text-xs text-muted-foreground">
        {t("projects.usage.loading")}
      </p>
    );
  }
  if (usage.isError) {
    return (
      <Alert role="alert">
        <AlertDescription className="flex flex-wrap items-center gap-2">
          {t("projects.usage.error")}
          <Button variant="outline" size="sm" onClick={() => void usage.refetch()}>
            {t("common.retry")}
          </Button>
        </AlertDescription>
      </Alert>
    );
  }
  const failed = usage.data?.failed ?? [];
  if (!failed.length) return null;
  return (
    <Alert role="note">
      <AlertDescription className="flex flex-wrap items-center gap-2">
        {t("projects.usage.partial", { count: failed.length, repos: failed.join(", ") })}
        <Button variant="outline" size="sm" onClick={() => void usage.refetch()}>
          {t("common.retry")}
        </Button>
      </AlertDescription>
    </Alert>
  );
}

function ProjectCard({ row, menu }: { row: Row; menu: ReactNode }) {
  const { t } = useI18n();
  const privileges = privilegesOf(row.project);
  const titleId = `project-card-${row.project.project_key}`;
  return (
    <Card role="group" aria-labelledby={titleId} className="h-full gap-3 py-4">
      <CardHeader className="flex flex-row items-start justify-between gap-2 px-4">
        <div className="flex flex-col gap-1">
          <CardTitle id={titleId}>
            <Link to={projectPath(row.project.project_key)} className="underline-offset-4 hover:underline">
              {row.name}
            </Link>
          </CardTitle>
          <CardDescription className="font-mono text-xs">{row.project.project_key}</CardDescription>
        </div>
        {menu}
      </CardHeader>
      <CardContent className="flex flex-col gap-3 px-4 text-sm">
        {row.project.description ? <p className="text-muted-foreground">{row.project.description}</p> : null}
        <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
          <dt className="text-muted-foreground">{t("projects.col.repositories")}</dt>
          <dd className="tabular-nums">{row.repoCount ?? "—"}</dd>
          <dt className="text-muted-foreground">{t("projects.field.privileges")}</dt>
          <dd className="flex flex-wrap gap-1">
            {privileges.length
              ? privileges.map((k) => (
                  <Badge key={k} variant="outline">
                    {t(PRIVILEGE_KEYS[k])}
                  </Badge>
                ))
              : t("projects.privileges.none")}
          </dd>
        </dl>
        <QuotaMeter used={row.used} quota={row.quota} />
      </CardContent>
    </Card>
  );
}
