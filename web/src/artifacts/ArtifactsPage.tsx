import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Navigate, useLocation, useNavigate, useSearchParams } from "react-router";
import { FileBrowser, type BrowserLocation, type FileBrowserLabels } from "@indentia/ui/file-browser";
import { FilterBar, type FilterDef } from "@indentia/ui/ops/data";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { ApiError, queries, TRASH_REPO } from "../api";
import { useProjectScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import {
  cacheRepo,
  createRepoAdapter,
  LIST_TIMEOUT_MS,
  createTrashAdapter,
  folderPath,
  repoClass,
  trimSlashes,
  type RepoClassName,
} from "./adapter";
import type { ItemChange } from "./actions/ItemActions";
import { ItemDetails } from "./ItemDetails";
import { TrashPane } from "./trash/TrashPane";
import { artifactsUrl, parseSplat } from "./paths";

/** Stands in for the trash can, which is not in the repository list. */
const TRASH_SUMMARY = { key: TRASH_REPO, type: "LOCAL", packageType: "Generic" };

const CLASSES: RepoClassName[] = ["local", "remote", "virtual", "federated"];
const FB_KEYS = [
  "back", "forward", "up", "refresh", "searchPlaceholder", "sources", "favorites", "views", "listView",
  "gridView", "columnName", "columnSize", "columnModified", "open", "copy", "cut", "paste", "rename", "delete",
  "download", "addFavorite", "removeFavorite", "newFolder", "newFolderName", "selectAll", "loadMore",
  "emptyTitle", "emptyDescription", "errorTitle", "retry", "refreshing", "viewSection", "itemsCount",
  "selectedCount", "clipboardCopy", "clipboardCut", "searchBreadcrumb",
] as const satisfies readonly (keyof FileBrowserLabels)[];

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

/**
 * The library labels a few landmarks itself (in Dutch); give them our
 * localised names after render. See UI-GAPS.md.
 */
function useLandmarkLabels(region: string, sources: string, location: string) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.querySelector('[role="region"]')?.setAttribute("aria-label", region);
    ref.current?.querySelector('nav[data-slot="breadcrumb"]')?.setAttribute("aria-label", location);
    ref.current?.querySelector('nav:not([data-slot="breadcrumb"])')?.setAttribute("aria-label", sources);
  });
  return ref;
}

export function ArtifactsPage() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const [project] = useProjectScope();
  const { repoKey, folder, file } = useBrowsePath();
  const repos = useQuery(queries.repositories(project ? { project } : {}));

  const q = params.get("q") ?? "";
  const cls = params.get("class") || undefined;
  const pkg = params.get("pkg") || undefined;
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
  const clearFilters = () =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        ["q", "class", "pkg"].forEach((k) => p.delete(k));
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
  const shown = useMemo(() => {
    const needle = q.trim().toLowerCase();
    return all.filter(
      (r) =>
        (!needle || r.key.toLowerCase().includes(needle)) &&
        (!cls || repoClass(r) === cls) &&
        (!pkg || r.packageType.toLowerCase() === pkg),
    );
  }, [all, q, cls, pkg]);

  const uncached = t("artifacts.uncached");
  const timeout = t("artifacts.listTimeout", { seconds: String(LIST_TIMEOUT_MS / 1000) });
  // The repository being browsed stays in the sidebar even when filtered out.
  const listed = useMemo(
    () => (current && !inTrash && !shown.includes(current) ? [current, ...shown] : shown),
    [current, inTrash, shown],
  );
  const trashLabel = t("trash.title");
  const adapters = useMemo(
    () => [
      ...listed.filter((r) => r.key !== TRASH_REPO).map((r) => createRepoAdapter(r, { uncached, timeout })),
      ...(trashOn ? [createTrashAdapter(trashLabel)] : []),
    ],
    [listed, uncached, timeout, trashOn, trashLabel],
  );

  const labels = useMemo(
    () => Object.fromEntries(FB_KEYS.map((k) => [k, t(`fb.${k}` as MessageKey)])) as FileBrowserLabels,
    [t],
  );
  const landmarks = useLandmarkLabels(t("artifacts.browser"), t("artifacts.sources"), t("artifacts.location"));

  // The FileBrowser owns its location once mounted. When the URL moves to a
  // folder the browser did not navigate to itself (link, back button, search
  // hit), remount it there.
  const urlFolder = repoKey ? `${repoKey}:${folderPath(folder)}` : "";
  const [mount, setMount] = useState({ key: urlFolder, folder: urlFolder });
  if (mount.folder !== urlFolder) setMount({ key: urlFolder, folder: urlFolder });
  // Bumped after a copy, move or delete so the browser lists the folder afresh.
  const [rev, setRev] = useState(0);
  const [status, setStatus] = useState("");
  const client = useQueryClient();

  const search = params.toString();
  const onNavigate = useCallback(
    (loc: BrowserLocation) => {
      if (loc.type !== "path") return;
      const next = `${loc.adapterId}:${folderPath(loc.path)}`;
      setMount((m) => ({ ...m, folder: next }));
      navigate(artifactsUrl(loc.adapterId, loc.path, true, search));
    },
    [navigate, search],
  );
  const onOpenFile = useCallback(
    (node: { path: string }, ctx: { adapter?: { id: string } }) => {
      if (ctx.adapter) navigate(artifactsUrl(ctx.adapter.id, node.path, false, search));
    },
    [navigate, search],
  );
  const onFolder = useCallback(() => {
    if (repoKey && file) navigate(artifactsUrl(repoKey, file, true, search), { replace: true });
  }, [navigate, repoKey, file, search]);

  const onChanged = useCallback(
    (change: ItemChange) => {
      setStatus(change.message);
      setRev((r) => r + 1);
      void client.invalidateQueries({ queryKey: ["storage"] });
      if (change.to) navigate(artifactsUrl(change.to.repo, change.to.path, change.to.folder, search));
    },
    [client, navigate, search],
  );

  const packageTypes = useMemo(
    () => [...new Set(all.map((r) => r.packageType))].sort((a, b) => a.localeCompare(b)),
    [all],
  );
  const filters: FilterDef[] = [
    {
      id: "class",
      label: t("artifacts.filter.class"),
      value: cls,
      options: CLASSES.map((c) => ({ value: c, label: t(`artifacts.class.${c}` as MessageKey) })),
    },
    {
      id: "pkg",
      label: t("artifacts.filter.packageType"),
      value: pkg,
      options: packageTypes.map((p) => ({ value: p.toLowerCase(), label: p })),
    },
  ];
  const filtered = Boolean(q.trim() || cls || pkg);

  let body;
  if (repos.isPending || (repoKey === TRASH_REPO && trash.isPending)) body = <Loading />;
  else if (repos.isError) body = <ErrorState error={repos.error} onRetry={() => repos.refetch()} />;
  else if (all.length === 0 && !inTrash) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t(project ? "artifacts.empty.project" : "artifacts.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("artifacts.empty.description")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  } else if (repoKey === TRASH_REPO && trash.isError && !(trash.error instanceof ApiError && trash.error.status === 404)) {
    body = <ErrorState error={trash.error} onRetry={() => trash.refetch()} />;
  } else if (repoKey && !current && cacheOwner(all, repoKey)) {
    // A remote's `<key>-cache` storage (named by storage summaries and
    // projects) is browsed through the remote itself, which merges it.
    const owner = cacheOwner(all, repoKey)!;
    return <Navigate replace to={artifactsUrl(owner.key, file ?? folder, !file, search)} />;
  } else if (repoKey && !current) {
    body = (
      <Alert variant="destructive" role="alert">
        <AlertDescription>
          {t(repoKey === TRASH_REPO ? "trash.off" : "artifacts.notFound", { key: repoKey })}
        </AlertDescription>
      </Alert>
    );
  } else if (shown.length === 0 && !inTrash) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("artifacts.noMatch.title")}</EmptyTitle>
          <EmptyDescription>{t("artifacts.noMatch.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" size="sm" onClick={clearFilters}>
            {t("artifacts.filter.clear")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else if (!current) {
    // `/artifacts` opens the first listed repository, so the URL always names one.
    return <Navigate replace to={artifactsUrl(listed[0].key, "", true, search)} />;
  } else {
    body = (
      <div ref={landmarks} className="ar-browser">
        <FileBrowser
          key={`${mount.key}#${rev}`}
          adapters={adapters}
          labels={labels}
          initialLocation={{ type: "path", adapterId: current.key, path: folderPath(folder) }}
          onNavigate={onNavigate}
          onOpenFile={onOpenFile}
          detailPanel={
            inTrash ? (
              <TrashPane path={trimSlashes(file ?? folder)} isFile={Boolean(file)} onFolder={onFolder} onChanged={onChanged} />
            ) : (
              <ItemDetails repo={current} path={trimSlashes(file ?? folder)} isFile={Boolean(file)} onFolder={onFolder} onChanged={onChanged} />
            )
          }
        />
      </div>
    );
  }

  return (
    <section className="flex flex-col gap-4">
      <PageHeading title={t("artifacts.title")} description={t("artifacts.description")} />
      <FilterBar
        searchValue={q}
        onSearchChange={(v) => setParam("q", v || undefined)}
        searchPlaceholder={t("artifacts.filter.name")}
        filters={filters}
        onFilterChange={setParam}
        onClearAll={clearFilters}
        viewToggle={
          repos.data && all.length > 0 ? (
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {filtered ? t("artifacts.count", { shown: shown.length, total: all.length }) : null}
            </span>
          ) : null
        }
      />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      {body}
    </section>
  );
}

/** The remote repository whose cache is stored under `key`, if any. */
function cacheOwner<R extends { key: string; type: string }>(repos: R[], key: string): R | undefined {
  return repos.find((r) => repoClass(r) === "remote" && cacheRepo(r.key) === key);
}
