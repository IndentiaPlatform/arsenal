import { useCallback, useEffect, useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Navigate, useLocation, useNavigate, useSearchParams } from "react-router";
import { ExternalLink, File, Folder, PanelRightClose, PanelRightOpen, Search, X } from "lucide-react";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button, buttonVariants } from "@indentia/ui/primitives/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Input } from "@indentia/ui/primitives/input";
import { ToggleGroup, ToggleGroupItem } from "@indentia/ui/primitives/toggle-group";
import { artifactoryPaths, buildUrl, queries, TRASH_REPO, type RepositorySummary } from "../api";
import { useProjectScope } from "../app/scope";
import { CopyButton } from "../components/CopyButton";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { cacheRepo, repoClass, trimSlashes, type RepoClassName } from "./adapter";
import type { ItemChange } from "./actions/ItemActions";
import { ConnectedItemActions } from "./actions/ItemMenu";
import { parentOf } from "./actions/model";
import { FolderView } from "./browse/FolderView";
import {
  countClasses,
  crumbs,
  defaultTreeSort,
  filterRepos,
  formatSort,
  groupRepos,
  parseScope,
  parseSort,
  scopeRepos,
  SEARCH_SCOPES,
  type SearchScope,
  type Sort,
} from "./browse/model";
import { repoFigures, treeServed } from "./browse/queries";
import { RepoTree } from "./browse/RepoTree";
import { SearchResults } from "./browse/SearchResults";
import { TreeControls } from "./browse/TreeControls";
import { DeployButton } from "./deploy/DeployDialog";
import { ItemDetails } from "./ItemDetails";
import { SetMeUpButton } from "../setmeup/SetMeUpDialog";
import { familyOf } from "../setmeup/model";
import { artifactsUrl, parseSplat } from "./paths";
import { TrashPane } from "./trash/TrashPane";

const CLASS_NAMES: RepoClassName[] = ["local", "remote", "virtual", "federated"];

/** Stands in for the trash can, which is not in the repository list. */
const TRASH_SUMMARY: RepositorySummary = { key: TRASH_REPO, type: "LOCAL", packageType: "Generic" };

/** The route splat, read from the raw pathname so a trailing "/" survives. */
function useBrowsePath(): { repoKey?: string; folder: string; file?: string } {
  const { pathname } = useLocation();
  const rest = pathname.replace(/^\/artifacts\/?/, "");
  if (!rest) return { folder: "" };
  const at = rest.indexOf("/");
  const repoKey = decodeURIComponent(at < 0 ? rest : rest.slice(0, at));
  const splat = at < 0 ? "" : rest.slice(at + 1).split("/").map(decodeURIComponent).join("/");
  return { repoKey, ...parseSplat(splat) };
}

/** `value`, once it has stopped changing for `ms`. */
function useDebounced<T>(value: T, ms: number): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const id = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(id);
  }, [value, ms]);
  return settled;
}

/**
 * The artifact browser: a tree of every repository in scope (grouped by
 * package type, with file counts and sizes), the open folder's figures and
 * contents, a search over the folder, the repository or everything, and a
 * details pane for the selected file (or, on request, the folder).
 */
export function ArtifactsPage() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const [project] = useProjectScope();
  const { repoKey, folder, file } = useBrowsePath();
  const repos = useQuery(queries.repositories(project ? { project } : {}));
  const counted = treeServed();
  const figures = useQuery(repoFigures());

  const q = params.get("q") ?? "";
  const scope = parseScope(params.get("in"));
  const repoFilter = params.get("rf") ?? "";
  // The tree's order and what it shows, kept in the URL like its filter.
  const treeCounted = counted && figures.isSuccess;
  const treeSort = parseSort(params.get("ts")) ?? defaultTreeSort(treeCounted);
  const classes = (params.get("tc") ?? "").split(",").filter((c): c is RepoClassName => CLASS_NAMES.includes(c as RepoClassName));
  const grouped = params.get("tg") !== "flat";
  const hideEmpty = params.get("te") === "hide";
  const detailsParam = params.get("details");
  const setParam = (name: string, value: string | undefined) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set(name, value);
        else p.delete(name);
        return p;
      },
      { replace: true },
    );

  // The trash can is a source only when it exists (its root answers 404 when it is off).
  const trash = useQuery({ ...queries.storage(TRASH_REPO, ""), retry: false });
  const trashOn = trash.isSuccess;
  const inTrash = repoKey === TRASH_REPO && trashOn;

  const all = useMemo(() => repos.data?.items ?? [], [repos.data]);
  const current = inTrash ? TRASH_SUMMARY : all.find((r) => r.key === repoKey);
  const classKey = classes.join(",");
  const named = useMemo(() => filterRepos(all, repoFilter, []), [all, repoFilter]);
  const classCounts = useMemo(() => countClasses(named), [named]);
  const filtered = useMemo(() => {
    const shown = filterRepos(named, "", classKey ? (classKey.split(",") as RepoClassName[]) : []);
    // The repository being browsed stays in the tree even when filtered out.
    return current && !inTrash && !shown.includes(current) ? [current, ...shown] : shown;
  }, [named, classKey, current, inTrash]);
  const sortKey = formatSort(treeSort);
  const narrowed = Boolean(repoFilter.trim());
  const groups = useMemo(
    () =>
      groupRepos(filtered, counted ? figures.data?.repositories : undefined, !narrowed, t("artifacts.tree.emptyGroup"), {
        sort: parseSort(sortKey),
        grouped,
        hideEmpty,
        keep: inTrash ? undefined : current?.key,
        allLabel: t("artifacts.tree.allGroup"),
      }),
    [filtered, counted, figures.data, narrowed, t, sortKey, grouped, hideEmpty, inTrash, current],
  );
  const ownFigures = groups.flatMap((g) => g.repos).find((e) => e.repo.key === repoKey)?.figures;

  const [status, setStatus] = useState("");
  const client = useQueryClient();
  const search = useMemo(() => {
    const p = new URLSearchParams(params);
    // A search does not follow the user into another folder.
    p.delete("q");
    p.delete("in");
    return p.toString();
  }, [params]);
  const keepSearch = params.toString();

  const openFolder = useCallback(
    (repo: string, path: string) => navigate(artifactsUrl(repo, path, true, repo === repoKey ? keepSearch : search)),
    [navigate, keepSearch, search, repoKey],
  );
  const openItem = useCallback(
    (path: string, isFolder: boolean) => {
      if (repoKey) navigate(artifactsUrl(repoKey, path, isFolder, isFolder ? search : keepSearch));
    },
    [navigate, repoKey, search, keepSearch],
  );
  const openHit = useCallback((repo: string, path: string) => navigate(artifactsUrl(repo, path, false, search)), [navigate, search]);
  const onFolder = useCallback(() => {
    if (repoKey && file) navigate(artifactsUrl(repoKey, file, true, keepSearch), { replace: true });
  }, [navigate, repoKey, file, keepSearch]);
  const onChanged = useCallback(
    (change: ItemChange) => {
      setStatus(change.message);
      void client.invalidateQueries({ queryKey: ["storage"] });
      if (change.to) navigate(artifactsUrl(change.to.repo, change.to.path, change.to.folder, keepSearch));
    },
    [client, navigate, keepSearch],
  );

  // A folder's details open beside the table; a file is selected.
  const openDetails = useCallback(
    (repo: string, path: string, isFolder: boolean) => {
      const p = new URLSearchParams(repo === repoKey ? keepSearch : search);
      if (isFolder) p.set("details", "1");
      navigate(artifactsUrl(repo, path, isFolder, p.toString()));
    },
    [navigate, keepSearch, search, repoKey],
  );
  const repoOf = useCallback((key: string) => all.find((r) => r.key === key), [all]);
  const treeActions = useMemo(
    () => ({ onChanged, onNotice: setStatus, onDetails: (repo: string, path: string) => openDetails(repo, path, true) }),
    [onChanged, openDetails],
  );

  const debounced = useDebounced(q, 300);

  if (repos.isPending || (repoKey === TRASH_REPO && trash.isPending)) return <Frame status={status}><Loading /></Frame>;
  if (repos.isError) return <Frame status={status}><ErrorState error={repos.error} onRetry={() => repos.refetch()} /></Frame>;
  if (all.length === 0 && !inTrash) {
    return (
      <Frame status={status}>
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t(project ? "artifacts.empty.project" : "artifacts.empty.title")}</EmptyTitle>
            <EmptyDescription>{t("artifacts.empty.description")}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      </Frame>
    );
  }
  if (repoKey && !current) {
    // A remote's `<key>-cache` storage (named by storage summaries and
    // projects) is browsed through the remote itself.
    const owner = all.find((r) => repoClass(r) === "remote" && cacheRepo(r.key) === repoKey);
    if (owner) return <Navigate replace to={artifactsUrl(owner.key, file ?? folder, !file, keepSearch)} />;
    return (
      <Frame status={status}>
        <Alert variant="destructive" role="alert">
          <AlertDescription>{t(repoKey === TRASH_REPO ? "trash.off" : "artifacts.notFound", { key: repoKey })}</AlertDescription>
        </Alert>
      </Frame>
    );
  }
  if (!current) {
    // `/artifacts` opens the largest repository, so the URL always names one.
    const first = groups[0]?.repos[0]?.repo ?? all[0];
    return <Navigate replace to={artifactsUrl(first.key, "", true, keepSearch)} />;
  }

  const path = trimSlashes(file ?? folder);
  const searching = scope !== "folder" && debounced.trim().length > 0;
  // Closed until asked for (or a file is selected), so the folder table keeps
  // the width; the Details button opens the folder's actions and tabs.
  const detailsOpen = detailsParam === "1";
  const showDetails = Boolean(file) || detailsOpen || inTrash;
  const cls = repoClass(current);
  const fullPath = path ? `${current.key}/${path}` : current.key;
  const nativeHref = buildUrl(artifactoryPaths.native(current.key, folder));
  const scopeLabel = (s: SearchScope) => t(`artifacts.search.scope.${s}` as MessageKey);

  return (
    <Frame status={status}>
      <div className="ar-browse" role="region" aria-label={t("artifacts.browser")} data-details={showDetails ? "open" : "closed"}>
        <aside className="ar-browse-tree" aria-label={t("artifacts.sources")}>
          <div className="sticky top-0 z-10 border-b bg-card p-2">
            <Input
              type="search"
              value={repoFilter}
              onChange={(e) => setParam("rf", e.target.value || undefined)}
              placeholder={t("artifacts.filter.name")}
              aria-label={t("artifacts.filter.name")}
              className="h-8 text-[13px]"
            />
            <TreeControls
              sort={treeSort}
              onSort={(s: Sort) =>
                setParam("ts", formatSort(s) === formatSort(defaultTreeSort(treeCounted)) ? undefined : formatSort(s))
              }
              counted={treeCounted}
              classes={classes}
              onClasses={(c) => setParam("tc", c.join(",") || undefined)}
              classCounts={classCounts}
              grouped={grouped}
              onGrouped={(g) => setParam("tg", g ? undefined : "flat")}
              hideEmpty={hideEmpty}
              onHideEmpty={(h) => setParam("te", h ? "hide" : undefined)}
            />
          </div>
          <RepoTree
            groups={groups}
            location={{ repo: current.key, folder }}
            onOpen={openFolder}
            counted={treeCounted}
            sort={treeSort}
            actions={treeActions}
            trash={trashOn ? { label: t("trash.title") } : undefined}
          />
        </aside>

        <div className="ar-browse-main">
          <div className="flex flex-wrap items-center gap-2 border-b px-3 py-2">
            <nav aria-label={t("artifacts.location")} className="flex min-w-0 flex-1 flex-wrap items-center gap-1 text-sm">
              <button type="button" className="font-semibold hover:underline" onClick={() => openFolder(current.key, "")}>
                {inTrash ? t("trash.title") : current.key}
              </button>
              {crumbs(folder).map((c) => (
                <span key={c.path} className="flex items-center gap-1">
                  <span aria-hidden className="text-muted-foreground">
                    /
                  </span>
                  <button type="button" className="hover:underline" onClick={() => openFolder(current.key, c.path)}>
                    {c.label}
                  </button>
                </span>
              ))}
              {file ? (
                <span className="flex items-center gap-1 text-muted-foreground">
                  <span aria-hidden>/</span>
                  {file.split("/").pop()}
                </span>
              ) : null}
              <CopyButton text={fullPath} label={t("artifacts.details.copyPath")} copiedLabel={t("artifacts.details.copied")} />
            </nav>
            <div className="flex items-center gap-1.5">
              {inTrash ? null : (
                <a
                  href={nativeHref}
                  target="_blank"
                  rel="noopener noreferrer"
                  className={buttonVariants({ variant: "ghost", size: "sm" })}
                  title={t("artifacts.native.title")}
                >
                  <ExternalLink aria-hidden />
                  {t("artifacts.native")}
                  <span className="sr-only"> ({t("artifacts.native.hint")})</span>
                </a>
              )}
              {!file && !inTrash && (cls === "local" || cls === "federated") && familyOf(current.packageType) !== "docker" ? (
                <DeployButton repo={current} folder={path} onChanged={onChanged} />
              ) : null}
              {!path && !inTrash ? <SetMeUpButton repo={current.key} /> : null}
              {!file && !inTrash ? (
                <ConnectedItemActions
                  repo={current}
                  path={path}
                  isFile={false}
                  variant="toolbar"
                  onChanged={onChanged}
                  onNotice={setStatus}
                />
              ) : null}
              {file || inTrash ? null : (
                <Button variant="ghost" size="sm" aria-pressed={detailsOpen} onClick={() => setParam("details", detailsOpen ? "0" : "1")}>
                  {detailsOpen ? <PanelRightClose aria-hidden /> : <PanelRightOpen aria-hidden />}
                  {t("artifacts.details")}
                </Button>
              )}
            </div>
          </div>

          {inTrash ? null : (
            <div className="flex flex-wrap items-center gap-2 border-b px-3 py-2">
              <div className="relative min-w-48 flex-1">
                <Search aria-hidden className="pointer-events-none absolute left-2 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
                <Input
                  type="search"
                  value={q}
                  onChange={(e) => setParam("q", e.target.value || undefined)}
                  placeholder={t(`artifacts.search.placeholder.${scope}` as MessageKey)}
                  aria-label={t("artifacts.search.label")}
                  className="h-8 pl-8 text-[13px]"
                />
              </div>
              <ToggleGroup
                type="single"
                variant="outline"
                size="sm"
                value={scope}
                onValueChange={(v) => v && setParam("in", v === "folder" ? undefined : v)}
                aria-label={t("artifacts.search.scope")}
              >
                {SEARCH_SCOPES.map((s) => (
                  <ToggleGroupItem key={s} value={s} className="px-2.5 text-xs">
                    {scopeLabel(s)}
                  </ToggleGroupItem>
                ))}
              </ToggleGroup>
            </div>
          )}

          <div className="ar-browse-content p-3">
            {inTrash ? (
              <TrashFolder folder={folder} onOpen={(p, isFolder) => openItem(p, isFolder)} selected={file} />
            ) : searching ? (
              <SearchResults
                q={debounced}
                repos={scopeRepos(scope, current.key, project ? all.map((r) => r.key) : undefined)}
                onOpen={openHit}
                repoOf={repoOf}
                onChanged={onChanged}
                onNotice={setStatus}
                onShowFolder={(repo, p) => openFolder(repo, parentOf(p))}
              />
            ) : (
              <FolderView
                key={`${current.key}/${folder}`}
                repo={current}
                folder={folder}
                repoFigures={ownFigures}
                filter={scope === "folder" ? q : ""}
                selected={file}
                onOpen={openItem}
                onChanged={onChanged}
                onNotice={setStatus}
                onDetails={(p, isFolder) => openDetails(current.key, p, isFolder)}
              />
            )}
          </div>
        </div>

        {showDetails ? (
          <aside className="ar-browse-details" aria-label={t("artifacts.details")}>
            {file && !inTrash ? (
              <div className="flex justify-end px-2 pt-1">
                <Button variant="ghost" size="icon" aria-label={t("artifacts.details.close")} onClick={() => openFolder(current.key, folder)}>
                  <X aria-hidden />
                </Button>
              </div>
            ) : null}
            {inTrash ? (
              <TrashPane path={path} isFile={Boolean(file)} onFolder={onFolder} onChanged={onChanged} />
            ) : (
              <ItemDetails repo={current} path={path} isFile={Boolean(file)} onFolder={onFolder} onChanged={onChanged} />
            )}
          </aside>
        ) : null}
      </div>
    </Frame>
  );
}

function Frame({ status, children }: { status: string; children: React.ReactNode }) {
  const { t } = useI18n();
  return (
    <section className="flex flex-col gap-3">
      <PageHeading title={t("artifacts.title")} description={t("artifacts.description")} />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      {children}
    </section>
  );
}

/** The trash can's folder: names only (its details and actions are in the details pane). */
function TrashFolder({ folder, selected, onOpen }: { folder: string; selected?: string; onOpen: (path: string, folder: boolean) => void }) {
  const { t } = useI18n();
  const item = useQuery(queries.storage(TRASH_REPO, folder));
  if (item.isPending) return <Loading />;
  if (item.isError) return <ErrorState error={item.error} onRetry={() => void item.refetch()} />;
  const children = [...(item.data.children ?? [])].sort((a, b) => Number(b.folder) - Number(a.folder) || a.uri.localeCompare(b.uri));
  if (children.length === 0) return <p className="px-3 py-6 text-center text-sm text-muted-foreground">{t("artifacts.browse.empty.title")}</p>;
  return (
    <ul role="list" className="flex flex-col text-[13px]">
      {children.map((c) => {
        const name = trimSlashes(c.uri);
        const path = folder ? `${folder}/${name}` : name;
        const Icon = c.folder ? Folder : File;
        return (
          <li key={path}>
            <button
              type="button"
              aria-current={selected === path ? "true" : undefined}
              onClick={() => onOpen(path, c.folder)}
              className="flex w-full items-center gap-2 rounded px-2 py-1 text-left hover:bg-accent/60 aria-[current=true]:bg-accent"
            >
              <Icon aria-hidden className={`size-4 ${c.folder ? "text-primary" : "text-muted-foreground"}`} />
              {name}
            </button>
          </li>
        );
      })}
    </ul>
  );
}
