/**
 * `/admin/projects/:key` (task 6.1): one project with an **Overview** tab
 * (details, storage quota, admin privileges; Edit settings and Delete) and a
 * **Storage** tab (`?tab=storage`: size per project repository), plus
 * **Members** (`/admin/projects/:key/members`) and **Roles**
 * (`/admin/projects/:key/roles`) of task 6.2, and **Shared repositories**
 * (`/admin/projects/:key/shared`) of task 6.3; the Storage rows have Project
 * sharing and Remove from project. Choosing another project in
 * the header scope opens that one, on the same tab.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { ArrowLeft, FolderOutput, MoreHorizontal, Pencil, Share2, Trash2 } from "lucide-react";
import { useMemo, useState } from "react";
import { Link, Navigate, useLocation, useNavigate, useParams, useSearchParams } from "react-router";
import { formatBytes } from "@indentia/ui/file-browser";
import { DataTable, MetadataPanel } from "@indentia/ui/ops/data";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Button } from "@indentia/ui/primitives/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@indentia/ui/primitives/dropdown-menu";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { ApiError, queries, type Project } from "../api";
import { useProjectScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { DeleteProjectDialog } from "./DeleteProjectDialog";
import { PRIVILEGE_KEYS } from "./labels";
import { PRIVILEGES, projectName, projectUsage, quotaOf, type RepoUsage } from "./model";
import { ProjectDialog } from "./ProjectDialog";
import { ProjectMembers } from "./ProjectMembers";
import { ProjectRoles } from "./ProjectRoles";
import { projectPath, UsageNotes } from "./ProjectsPage";
import { QuotaMeter } from "./QuotaMeter";
import { SharedRepositories } from "./SharedRepositories";
import { DetachRepositoryDialog, ProjectSharingDialog, sharingServed } from "./SharingDialogs";

/** Tabs with their own path (tasks 6.2 and 6.3). */
export type ProjectSection = "members" | "roles" | "shared";
type Tab = "overview" | "storage" | ProjectSection;
const TABS: Tab[] = ["overview", "storage", "members", "roles", "shared"];
const SECTIONS: string[] = ["members", "roles", "shared"];

export function ProjectPage({ section }: { section?: ProjectSection }) {
  const { key = "" } = useParams();
  const [scope] = useProjectScope();
  const { search } = useLocation();
  // Another project chosen in the header: show that one.
  if (scope && scope !== key) return <Navigate replace to={`${projectPath(scope)}${section ? `/${section}` : ""}${search}`} />;
  return <ProjectView key={key} projectKey={key} section={section} />;
}

function ProjectView({ projectKey, section }: { projectKey: string; section?: ProjectSection }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [params] = useSearchParams();
  const tab: Tab = section ?? (params.get("tab") === "storage" ? "storage" : "overview");
  const detail = useQuery(queries.project(projectKey));
  const list = useQuery(queries.projects());
  const [editing, setEditing] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [status, setStatus] = useState("");

  // Members, Roles and Shared repositories have their own path; Storage is `?tab=storage`. Only the header scope is carried over.
  const setTab = (next: string) => {
    const p = new URLSearchParams();
    const scope = params.get("project");
    if (scope) p.set("project", scope);
    if (next === "storage") p.set("tab", next);
    const suffix = SECTIONS.includes(next) ? `/${next}` : "";
    const query = p.toString();
    navigate(`${projectPath(projectKey)}${suffix}${query ? `?${query}` : ""}`, { replace: true });
  };

  const back = (
    <Button asChild variant="ghost" size="sm" className="self-start">
      <Link to="/admin/projects">
        <ArrowLeft aria-hidden="true" />
        {t("projects.back")}
      </Link>
    </Button>
  );

  if (detail.isPending) return <Loading />;
  if (detail.isError) {
    if (detail.error instanceof ApiError && detail.error.status === 404) {
      return (
        <section className="flex flex-col gap-4">
          {back}
          <Empty className="border">
            <EmptyHeader>
              <EmptyTitle>{t("projects.notFound.title")}</EmptyTitle>
              <EmptyDescription>{t("projects.notFound.description", { key: projectKey })}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        </section>
      );
    }
    return (
      <section className="flex flex-col gap-4">
        {back}
        <ErrorState error={detail.error} onRetry={() => void detail.refetch()} />
      </section>
    );
  }

  const project = detail.data;
  return (
    <section className="flex flex-col gap-4">
      {back}
      <PageHeading
        title={projectName(project)}
        description={t("projects.page.description", { key: project.project_key })}
        actions={
          <>
            <Button type="button" variant="outline" onClick={() => setEditing(true)}>
              <Pencil aria-hidden="true" />
              {t("projects.action.edit")}
            </Button>
            <Button type="button" variant="destructive" onClick={() => setDeleting(true)}>
              <Trash2 aria-hidden="true" />
              {t("users.action.delete")}
            </Button>
          </>
        }
      />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      <Tabs value={tab} onValueChange={setTab}>
        <TabsList variant="line" aria-label={t("projects.tabs")}>
          {TABS.map((k) => (
            <TabsTrigger key={k} value={k}>
              {t(`projects.tab.${k}`)}
            </TabsTrigger>
          ))}
        </TabsList>
        <TabsContent value="overview" className="pt-4">
          <Overview project={project} />
        </TabsContent>
        <TabsContent value="storage" className="pt-4">
          <Storage project={project} onStatus={setStatus} />
        </TabsContent>
        <TabsContent value="members" className="pt-4">
          {tab === "members" ? <ProjectMembers projectKey={project.project_key} /> : null}
        </TabsContent>
        <TabsContent value="roles" className="pt-4">
          {tab === "roles" ? <ProjectRoles projectKey={project.project_key} /> : null}
        </TabsContent>
        <TabsContent value="shared" className="pt-4">
          {tab === "shared" ? <SharedRepositories projectKey={project.project_key} onStatus={setStatus} /> : null}
        </TabsContent>
      </Tabs>
      {editing ? (
        <ProjectDialog
          project={project}
          existing={list.data ?? [project]}
          onClose={() => setEditing(false)}
          onSaved={(message) => setStatus(message)}
        />
      ) : null}
      {deleting ? (
        <DeleteProjectDialog
          project={project}
          onClose={() => setDeleting(false)}
          onDeleted={(message) => navigate("/admin/projects", { replace: true, state: { status: message } })}
        />
      ) : null}
    </section>
  );
}

function Overview({ project }: { project: Project }) {
  const { t } = useI18n();
  const usage = useQuery(queries.projectRepositories());
  const u = usage.data ? projectUsage(usage.data, project.project_key) : undefined;
  return (
    <div className="flex flex-col gap-4">
      <UsageNotes usage={usage} />
      <MetadataPanel
        sections={[
          {
            id: "details",
            title: t("projects.section.details"),
            fields: [
              { label: t("projects.field.name"), value: projectName(project) },
              { label: t("projects.field.key"), value: project.project_key },
              { label: t("projects.field.description"), value: project.description || "—" },
              { label: t("projects.col.repositories"), value: u ? String(u.repos.length) : "—" },
            ],
          },
          {
            id: "quota",
            title: t("projects.section.quota"),
            fields: [{ label: t("projects.col.storage"), value: <QuotaMeter used={u?.bytes} quota={quotaOf(project)} /> }],
          },
          {
            id: "privileges",
            title: t("projects.field.privileges"),
            fields: PRIVILEGES.map((k) => ({
              label: t(PRIVILEGE_KEYS[k]),
              value: project.admin_privileges?.[k] === true ? t("projects.privilege.yes") : t("projects.privilege.no"),
            })),
          },
        ]}
      />
    </div>
  );
}

function Storage({ project, onStatus }: { project: Project; onStatus: (message: string) => void }) {
  const { t } = useI18n();
  const [sharing, setSharing] = useState<string>();
  const [detaching, setDetaching] = useState<string>();
  const usage = useQuery(queries.projectRepositories());
  const u = useMemo(() => (usage.data ? projectUsage(usage.data, project.project_key) : undefined), [usage.data, project.project_key]);
  const columns = useMemo<ColumnDef<RepoUsage, unknown>[]>(
    () => [
      {
        id: "key",
        accessorKey: "key",
        header: t("projects.storage.col.repository"),
        cell: ({ row }) => (
          <Link to={`/artifacts/${encodeURIComponent(row.original.key)}`} className="font-medium underline-offset-4 hover:underline">
            {row.original.key}
          </Link>
        ),
      },
      { id: "type", accessorKey: "type", header: t("projects.storage.col.type"), cell: ({ row }) => row.original.type || "—" },
      { id: "packageType", accessorKey: "packageType", header: t("projects.storage.col.packageType"), cell: ({ row }) => row.original.packageType || "—" },
      {
        id: "bytes",
        accessorFn: (r) => r.bytes ?? -1,
        header: t("projects.storage.col.size"),
        cell: ({ row }) => <span className="tabular-nums">{row.original.bytes === undefined ? "—" : formatBytes(row.original.bytes)}</span>,
      },
      { id: "files", accessorKey: "files", header: t("projects.storage.col.files"), cell: ({ row }) => <span className="tabular-nums">{row.original.files}</span> },
      {
        id: "menu",
        enableSorting: false,
        header: () => <span className="sr-only">{t("users.col.actions")}</span>,
        cell: ({ row }) => (
          <DropdownMenu modal={false}>
            <DropdownMenuTrigger asChild>
              <Button type="button" variant="ghost" size="icon" aria-label={t("repos.actions", { key: row.original.key })}>
                <MoreHorizontal aria-hidden="true" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              {sharingServed() ? (
                <>
                  <DropdownMenuItem onSelect={() => setSharing(row.original.key)}>
                    <Share2 aria-hidden="true" />
                    {t("sharing.action.open")}
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                </>
              ) : null}
              <DropdownMenuItem variant="destructive" onSelect={() => setDetaching(row.original.key)}>
                <FolderOutput aria-hidden="true" />
                {t("sharing.action.detach")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        ),
      },
    ],
    [t],
  );

  if (usage.isPending) return <Loading />;
  if (usage.isError) return <ErrorState error={usage.error} onRetry={() => void usage.refetch()} />;
  return (
    <div className="flex flex-col gap-4">
      <UsageNotes usage={usage} />
      <QuotaMeter used={u?.bytes} quota={quotaOf(project)} />
      {!u?.repos.length ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t("projects.storage.empty.title")}</EmptyTitle>
            <EmptyDescription>{t("projects.storage.empty.description")}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <section aria-label={t("projects.storage.list")} className="flex flex-col gap-2">
          <DataTable columns={columns} data={u.repos} getRowId={(r) => r.key} maxHeight="70vh" emptyLabel={t("projects.storage.empty.title")} />
          <p className="text-xs text-muted-foreground">
            {t("projects.storage.total", { count: u.repos.length, size: formatBytes(u.bytes), files: u.files })}
          </p>
        </section>
      )}
      {sharing ? <ProjectSharingDialog repo={sharing} owner={project.project_key} onClose={() => setSharing(undefined)} onDone={onStatus} /> : null}
      {detaching ? (
        <DetachRepositoryDialog repo={detaching} project={project.project_key} onClose={() => setDetaching(undefined)} onDone={onStatus} />
      ) : null}
    </div>
  );
}
