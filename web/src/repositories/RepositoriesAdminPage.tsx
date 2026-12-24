/**
 * `/admin/repositories` (task 3.1): every repository of the header project
 * scope, by class (All, Local, Remote, Virtual, Federated) plus the
 * **Recently viewed** and **Inactive** views. View, name filter, package type
 * and page live in the URL (`view`, `q`, `pkg`, `page`), and so does the
 * layout (`layout=tree` shows files and sizes as a tree). Row actions: Edit,
 * Set me up, Push configuration and Federation status (federated, task
 * 3.5), Project sharing (task 6.3), Delete; several rows can be deleted at once.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import {
  Activity,
  ChevronDown,
  FolderSymlink,
  Globe,
  HardDrive,
  Layers,
  List,
  ListTree,
  MoreHorizontal,
  Network,
  Pencil,
  Plus,
  Settings2,
  Share2,
  Trash2,
  Zap,
} from "lucide-react";
import { createElement, useMemo, useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router";
import { formatBytes } from "@indentia/ui/file-browser";
import { DataTable, FilterBar, type FilterDef } from "@indentia/ui/ops/data";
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
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@indentia/ui/primitives/dropdown-menu";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { ToggleGroup, ToggleGroupItem } from "@indentia/ui/primitives/toggle-group";
import { artifactory, queries, type RepoClass, type RepoDeleteReport } from "../api";
import { served } from "../api/served";
import { useProjectScope, withScope } from "../app/scope";
import { packageIcon } from "../artifacts/adapter";
import { PagePagination } from "../components/PagePagination";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { wildcardMatcher } from "../search/model";
import { repositoryUsages } from "../projects/model";
import { ProjectSharingDialog, sharingServed } from "../projects/SharingDialogs";
import { SetMeUpDialog } from "../setmeup/SetMeUpDialog";
import { FederationStatusDialog } from "./FederationStatusDialog";
import { StorageTreeView } from "./StorageTreeView";
import {
  buildRows,
  CLASSES,
  configIndex,
  editUrl,
  isView,
  readRecentRepos,
  recordRecentRepo,
  rowsForView,
  type RepoRow,
  type RepoView,
  type Usage,
} from "./model";

export const PAGE_SIZE = 25;

const VIEW_KEYS: Record<RepoView, MessageKey> = {
  all: "repos.view.all",
  local: "repos.view.local",
  remote: "repos.view.remote",
  virtual: "repos.view.virtual",
  federated: "repos.view.federated",
  recent: "repos.view.recent",
  inactive: "repos.view.inactive",
};
const TAB_ORDER: RepoView[] = ["all", ...CLASSES, "recent", "inactive"];

function useRepositoryRows(view: RepoView, pkg: string | undefined) {
  const [project] = useProjectScope();
  const scope = project ? { project } : {};
  const type = (CLASSES as string[]).includes(view) ? (view as RepoClass) : undefined;
  const all = useQuery(queries.repositories(scope));
  const list = useQuery(queries.repositories({ ...scope, ...(type ? { type } : {}), ...(pkg ? { packageType: pkg } : {}) }));
  const configs = useQuery(queries.repositoryConfigurations());
  // Last activity is extra information: the table does not wait for it or fail on it.
  const activity = useQuery(queries.repositoryActivity());
  // Files and size are extra information too. They come from the server's cached storage
  // rollup, which answers at once; a server without it falls back to the storage summary,
  // which counts every file and is slow on a large registry.
  const tree = useQuery(queries.storageTree());
  const treeServed = served("GET /artifactory/api/v1/storage/tree");
  const storage = useQuery({ ...queries.storageInfo(), staleTime: 60_000, enabled: !treeServed });
  const usage = useMemo((): Usage[] | undefined => {
    if (treeServed) return tree.data?.repositories?.map((n) => ({ key: n.name, files: n.files, bytes: n.bytes }));
    return storage.data ? repositoryUsages(storage.data) : undefined;
  }, [treeServed, tree.data, storage.data]);
  const index = useMemo(() => configIndex(configs.data), [configs.data]);
  const rows = useMemo(
    () => buildRows(list.data?.items ?? [], index, activity.data, usage),
    [list.data, index, activity.data, usage],
  );
  const failed = [all, list, configs].find((q) => q.isError);
  return {
    project,
    all: all.data?.items ?? [],
    rows,
    usagePending: treeServed ? tree.isPending : storage.isPending,
    isPending: all.isPending || list.isPending || configs.isPending,
    error: failed?.error,
    retry: () => void failed?.refetch(),
  };
}

export function RepositoriesAdminPage() {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const view: RepoView = isView(params.get("view")) ? (params.get("view") as RepoView) : "all";
  const q = params.get("q") ?? "";
  const pkg = params.get("pkg") || undefined;
  const pageParam = Number(params.get("page") ?? 1);
  const layout = params.get("layout") === "tree" ? "tree" : "list";

  const { project, all, rows, usagePending, isPending, error, retry } = useRepositoryRows(view, pkg);
  /** A files or size cell: the value, "…" while the storage summary loads, "—" when it has none. */
  const usageCell = (v: number | undefined, format: (n: number) => string) => (v === undefined ? (usagePending ? "…" : "—") : format(v));
  const [recent, setRecent] = useState(readRecentRepos);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [setupFor, setSetupFor] = useState<string>();
  const [deleting, setDeleting] = useState<string[]>();
  const [status, setStatus] = useState("");
  const [statusFor, setStatusFor] = useState<string>();
  const [sharingFor, setSharingFor] = useState<RepoRow>();
  const [pushError, setPushError] = useState<string>();
  const push = useMutation({
    mutationFn: (key: string) => artifactory.federationConfigSync(key),
    onMutate: (key) => {
      setPushError(undefined);
      setStatus(t("repos.push.pending", { key }));
    },
    onSuccess: (_r, key) => setStatus(t("fed.push.done", { key })),
    onError: (e) => {
      setStatus("");
      setPushError(e instanceof Error ? e.message : String(e));
    },
  });

  const update = (changes: Record<string, string | undefined>) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        for (const [k, v] of Object.entries(changes)) {
          if (v) p.set(k, v);
          else p.delete(k);
        }
        return p;
      },
      { replace: true },
    );
  const clearFilters = () => update({ q: undefined, pkg: undefined, page: undefined });

  const shown = useMemo(() => {
    const match = q.trim() ? wildcardMatcher(q) : () => true;
    return rowsForView(rows, view, recent).filter((r) => match(r.key));
  }, [rows, view, recent, q]);
  const pages = Math.max(1, Math.ceil(shown.length / PAGE_SIZE));
  const page = Math.min(Math.max(1, Number.isFinite(pageParam) ? Math.floor(pageParam) : 1), pages);
  const pageRows = shown.slice((page - 1) * PAGE_SIZE, page * PAGE_SIZE);

  const types = useMemo(() => {
    const m = new Map(all.map((r) => [r.packageType.toLowerCase(), r.packageType]));
    return [...m.entries()].sort(([, a], [, b]) => a.localeCompare(b));
  }, [all]);
  const filters: FilterDef[] = [
    { id: "pkg", label: t("repos.filter.type"), value: pkg, options: types.map(([value, label]) => ({ value, label })) },
  ];
  const filtered = Boolean(q.trim() || pkg);

  const openEditor = (row: RepoRow, tab?: string) => {
    setRecent(recordRecentRepo(row.key));
    navigate(withScope(editUrl(row, tab), project));
  };
  const toggle = (key: string, on: boolean) =>
    setSelected((prev) => {
      const next = new Set(prev);
      if (on) next.add(key);
      else next.delete(key);
      return next;
    });
  const pageKeys = pageRows.map((r) => r.key);
  const pageSelected = pageKeys.filter((k) => selected.has(k)).length;

  const multiSiteLabel = (m: RepoRow["multiSite"]) =>
    m === "both" ? t("repos.multiSite.both") : m === "federation" ? t("repos.multiSite.federation") : t("repos.multiSite.replication");
  const showClass = !(CLASSES as string[]).includes(view);

  const columns: ColumnDef<RepoRow, unknown>[] = [
    {
      id: "select",
      enableSorting: false,
      header: () => (
        <Checkbox
          aria-label={t("repos.selectPage")}
          checked={pageSelected === 0 ? false : pageSelected === pageKeys.length ? true : "indeterminate"}
          onCheckedChange={(v) =>
            setSelected((prev) => {
              const next = new Set(prev);
              for (const k of pageKeys) {
                if (v === true) next.add(k);
                else next.delete(k);
              }
              return next;
            })
          }
        />
      ),
      cell: ({ row }) => (
        <Checkbox
          aria-label={t("repos.selectRow", { key: row.original.key })}
          checked={selected.has(row.original.key)}
          onCheckedChange={(v) => toggle(row.original.key, v === true)}
        />
      ),
    },
    {
      id: "key",
      accessorKey: "key",
      header: t("repos.col.key"),
      cell: ({ row }) => (
        <span className="flex min-w-0 flex-col">
          <span className="flex items-center gap-2">
            {createElement(packageIcon(row.original.packageType), { "aria-hidden": true, className: "size-4 shrink-0 text-muted-foreground" })}
            <Link
              className="font-medium text-primary hover:underline"
              to={withScope(`/artifacts/${encodeURIComponent(row.original.key)}/`, project)}
            >
              {row.original.key}
            </Link>
          </span>
          {row.original.description ? <span className="truncate text-xs text-muted-foreground">{row.original.description}</span> : null}
        </span>
      ),
    },
    { id: "packageType", accessorKey: "packageType", header: t("repos.col.type") },
    ...(showClass
      ? [{ id: "class", accessorFn: (r: RepoRow) => t(VIEW_KEYS[r.rclass]), header: t("repos.col.class") } as ColumnDef<RepoRow, unknown>]
      : []),
    {
      id: "files",
      accessorFn: (r) => r.files ?? -1,
      header: t("repos.col.files"),
      cell: ({ row }) => <span className="tabular-nums">{usageCell(row.original.files, (n) => n.toLocaleString(locale))}</span>,
    },
    {
      id: "size",
      accessorFn: (r) => r.bytes ?? -1,
      header: () => <span title={t("repos.col.sizeHint")}>{t("repos.col.size")}</span>,
      cell: ({ row }) => <span className="tabular-nums">{usageCell(row.original.bytes, formatBytes)}</span>,
    },
    {
      id: "lastActivity",
      accessorFn: (r) => r.lastActivity ?? "",
      header: t("repos.col.lastActivity"),
      cell: ({ row }) => formatDate(row.original.lastActivity, locale),
    },
    { id: "project", accessorFn: (r) => r.projectKey ?? "", header: t("repos.col.project"), cell: ({ row }) => row.original.projectKey ?? "—" },
    {
      id: "multiSite",
      accessorFn: (r) => r.multiSite ?? "",
      header: t("repos.col.multiSite"),
      cell: ({ row }) => (row.original.multiSite ? <Badge variant="secondary">{multiSiteLabel(row.original.multiSite)}</Badge> : "—"),
    },
    {
      id: "status",
      accessorFn: (r) => r.inactive.length,
      header: t("repos.col.status"),
      cell: ({ row }) =>
        row.original.inactive.length === 0 ? (
          <span className="text-muted-foreground">{t("repos.status.active")}</span>
        ) : (
          <span className="flex flex-wrap gap-1">
            {row.original.inactive.map((r) => (
              <Badge key={r} variant="outline">
                {t(`repos.inactive.${r}`)}
              </Badge>
            ))}
          </span>
        ),
    },
    {
      id: "actions",
      enableSorting: false,
      header: () => <span className="sr-only">{t("repos.col.actions")}</span>,
      cell: ({ row }) => (
        <DropdownMenu modal={false}>
          <DropdownMenuTrigger asChild>
            <Button type="button" variant="ghost" size="icon" aria-label={t("repos.actions", { key: row.original.key })}>
              <MoreHorizontal aria-hidden="true" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuItem onSelect={() => openEditor(row.original)}>
              <Pencil aria-hidden="true" />
              {t("repos.action.edit")}
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => setSetupFor(row.original.key)}>
              <Settings2 aria-hidden="true" />
              {t("setmeup.open")}
            </DropdownMenuItem>
            {sharingServed() ? (
              <DropdownMenuItem onSelect={() => setSharingFor(row.original)}>
                <FolderSymlink aria-hidden="true" />
                {t("sharing.action.open")}
              </DropdownMenuItem>
            ) : null}
            {row.original.rclass === "federated" ? (
              <>
                <DropdownMenuItem disabled={push.isPending} onSelect={() => push.mutate(row.original.key)}>
                  <Share2 aria-hidden="true" />
                  {t("repos.action.push")}
                </DropdownMenuItem>
                <DropdownMenuItem onSelect={() => setStatusFor(row.original.key)}>
                  <Activity aria-hidden="true" />
                  {t("repos.action.status")}
                </DropdownMenuItem>
              </>
            ) : null}
            <DropdownMenuSeparator />
            <DropdownMenuItem variant="destructive" onSelect={() => setDeleting([row.original.key])}>
              <Trash2 aria-hidden="true" />
              {t("repos.action.delete")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      ),
    },
  ];

  let body;
  if (isPending && !error) body = <Loading />;
  else if (error) body = <ErrorState error={error} onRetry={retry} />;
  else if (all.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t(project ? "repos.empty.project" : "repos.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("repos.empty.description")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  } else if (shown.length === 0 && !filtered) {
    const [title, hint]: [string, string] =
      view === "recent"
        ? [t("repos.recent.empty"), t("repos.recent.hint")]
        : view === "inactive"
          ? [t("repos.inactive.empty"), t("repos.inactive.hint")]
          : [t("repos.view.empty", { view: t(VIEW_KEYS[view]) }), t("repos.empty.description")];
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{title}</EmptyTitle>
          <EmptyDescription>{hint}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  } else if (shown.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("repos.noMatch.title")}</EmptyTitle>
          <EmptyDescription>{t("repos.noMatch.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" size="sm" onClick={clearFilters}>
            {t("repos.filter.clear")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else if (layout === "tree") {
    body = <StorageTreeView rows={shown} />;
  } else {
    body = (
      <section aria-label={t("repos.list")} className="flex flex-col gap-2">
        <DataTable columns={columns} data={pageRows} getRowId={(r) => r.key} emptyLabel={t("repos.noMatch.title")} />
        <PagePagination page={page} pages={pages} label={t("repos.pagination")} replace />
      </section>
    );
  }

  return (
    <section className="flex flex-col gap-4">
      <PageHeading
        title={t("repos.title")}
        description={t("repos.description")}
        actions={
          <DropdownMenu modal={false}>
            <DropdownMenuTrigger asChild>
              <Button type="button">
                <Plus aria-hidden="true" />
                {t("repos.new")}
                <ChevronDown aria-hidden="true" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuItem onSelect={() => navigate(withScope("/admin/repositories/new/local", project))}>
                <HardDrive aria-hidden="true" />
                {t("repos.new.local")}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => navigate(withScope("/admin/repositories/new/remote", project))}>
                <Globe aria-hidden="true" />
                {t("repos.new.remote")}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => navigate(withScope("/admin/repositories/new/virtual", project))}>
                <Layers aria-hidden="true" />
                {t("repos.new.virtual")}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => navigate(withScope("/admin/repositories/new/federated", project))}>
                <Network aria-hidden="true" />
                {t("repos.new.federated")}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem onSelect={() => navigate(withScope("/admin/repositories/new/quick", project))}>
                <Zap aria-hidden="true" />
                {t("repos.new.quick")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        }
      />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      {pushError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{pushError}</AlertDescription>
        </Alert>
      ) : null}
      <Tabs
        value={view}
        onValueChange={(v) => {
          setSelected(new Set());
          update({ view: v === "all" ? undefined : v, page: undefined });
        }}
      >
        <TabsList variant="line" aria-label={t("repos.views")}>
          {TAB_ORDER.map((v) => (
            <TabsTrigger key={v} value={v}>
              {t(VIEW_KEYS[v])}
            </TabsTrigger>
          ))}
        </TabsList>
        {TAB_ORDER.map((v) => (
          <TabsContent key={v} value={v} className="flex flex-col gap-4 pt-2">
            {v === view ? (
              <>
                <FilterBar
                  searchValue={q}
                  onSearchChange={(s) => update({ q: s || undefined, page: undefined })}
                  searchPlaceholder={t("repos.filter.name")}
                  filters={filters}
                  onFilterChange={(id, value) => update({ [id]: value, page: undefined })}
                  onClearAll={clearFilters}
                  viewToggle={
                    <span className="flex items-center gap-3">
                      {selected.size > 0 ? (
                        <Button variant="destructive" size="sm" onClick={() => setDeleting([...selected].sort())}>
                          <Trash2 aria-hidden="true" />
                          {t("repos.deleteSelected", { count: selected.size })}
                        </Button>
                      ) : null}
                      {!isPending && !error ? (
                        <span className="text-xs text-muted-foreground" aria-live="polite">
                          {t("repos.count", { total: shown.length })}
                        </span>
                      ) : null}
                      <ToggleGroup
                        type="single"
                        variant="outline"
                        size="sm"
                        aria-label={t("repos.layout")}
                        value={layout}
                        onValueChange={(v) => (v ? update({ layout: v === "tree" ? "tree" : undefined, page: undefined }) : undefined)}
                      >
                        <ToggleGroupItem value="list" aria-label={t("repos.layout.list")} title={t("repos.layout.list")}>
                          <List aria-hidden="true" />
                        </ToggleGroupItem>
                        <ToggleGroupItem value="tree" aria-label={t("repos.layout.tree")} title={t("repos.layout.tree")}>
                          <ListTree aria-hidden="true" />
                        </ToggleGroupItem>
                      </ToggleGroup>
                    </span>
                  }
                />
                {body}
              </>
            ) : null}
          </TabsContent>
        ))}
      </Tabs>
      {setupFor ? <SetMeUpDialog initial={setupFor} onClose={() => setSetupFor(undefined)} /> : null}
      {sharingFor ? (
        <ProjectSharingDialog repo={sharingFor.key} owner={sharingFor.projectKey} onClose={() => setSharingFor(undefined)} onDone={setStatus} />
      ) : null}
      {statusFor ? <FederationStatusDialog repoKey={statusFor} onClose={() => setStatusFor(undefined)} /> : null}
      {deleting ? (
        <DeleteRepositoriesDialog
          keys={deleting}
          onClose={() => setDeleting(undefined)}
          onDone={(gone, message) => {
            setSelected((prev) => new Set([...prev].filter((k) => !gone.includes(k))));
            setStatus(message);
          }}
        />
      ) : null}
    </section>
  );
}

/** Confirm and delete one repository (`DELETE …/repositories/{key}`) or several (`DELETE …/v2/repositories/batch`). */
export function DeleteRepositoriesDialog({
  keys,
  onClose,
  onDone,
}: {
  keys: string[];
  onClose: () => void;
  onDone: (deleted: string[], message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [failed, setFailed] = useState<RepoDeleteReport[]>([]);
  const remove = useMutation({
    mutationFn: async (): Promise<RepoDeleteReport[]> => {
      if (keys.length === 1) {
        await artifactory.deleteRepository(keys[0]);
        return [{ repoKey: keys[0], success: true }];
      }
      return artifactory.deleteRepositories(keys);
    },
    onSuccess: async (reports) => {
      const gone = reports.filter((r) => r.success).map((r) => r.repoKey);
      await client.invalidateQueries({ queryKey: ["repositories"] });
      const bad = reports.filter((r) => !r.success);
      if (gone.length) onDone(gone, t("repos.deleted", { keys: gone.join(", ") }));
      if (bad.length) setFailed(bad);
      else onClose();
    },
  });
  const single = keys.length === 1;
  return (
    <AlertDialog open onOpenChange={(o) => (o ? null : onClose())}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{single ? t("repos.delete.title", { key: keys[0] }) : t("repos.delete.titleMany", { count: keys.length })}</AlertDialogTitle>
          <AlertDialogDescription>{t("repos.delete.hint")}</AlertDialogDescription>
        </AlertDialogHeader>
        {single ? null : (
          <ul aria-label={t("repos.delete.list")} className="max-h-48 list-disc overflow-auto pl-6 font-mono text-sm">
            {keys.map((k) => (
              <li key={k}>{k}</li>
            ))}
          </ul>
        )}
        {remove.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{remove.error instanceof Error ? remove.error.message : String(remove.error)}</AlertDescription>
          </Alert>
        ) : null}
        {failed.length ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>
              <span>{t("repos.delete.partial")}</span>
              <ul className="list-disc pl-6">
                {failed.map((f) => (
                  <li key={f.repoKey}>
                    <span className="font-mono">{f.repoKey}</span>: {f.statusMsg}
                  </li>
                ))}
              </ul>
            </AlertDescription>
          </Alert>
        ) : null}
        <AlertDialogFooter>
          <AlertDialogCancel>{failed.length ? t("common.close") : t("common.cancel")}</AlertDialogCancel>
          {failed.length ? null : (
            <AlertDialogAction
              variant="destructive"
              disabled={remove.isPending}
              onClick={(e) => {
                // Stay open until the server answered, so an error can be shown.
                e.preventDefault();
                remove.mutate();
              }}
            >
              {t("repos.action.delete")}
            </AlertDialogAction>
          )}
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
