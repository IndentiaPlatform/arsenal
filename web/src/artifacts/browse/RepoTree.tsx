/**
 * Left pane of the artifact browser: every repository in scope, grouped by
 * package type (or in one list) in the order the user picked (largest
 * first by default), each with its file count and size; the repositories
 * that hold nothing are folded into one group at the bottom. A repository
 * or folder opens one level at a time (sub-folders with their own counts
 * from the server's storage rollup, or from the listing where the rollup
 * has none, as for a virtual repository), in the same order.
 */
import { createElement, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronDown, ChevronRight, Folder, Trash2 } from "lucide-react";
import { formatBytes } from "@indentia/ui/file-browser";
import { TRASH_REPO } from "../../api";
import { useI18n } from "../../i18n/i18n";
import type { MessageKey } from "../../i18n/messages";
import { packageIcon } from "../adapter";
import { compareBy, EMPTY_GROUP, isEmptyRepo, type RepoEntry, type RepoGroup, type Sort } from "./model";
import { folderFigures, folderListing } from "./queries";
import type { ItemChange } from "../actions/ItemActions";
import { ItemMenu } from "../actions/ItemMenu";

const cn = (...c: (string | false | undefined)[]) => c.filter(Boolean).join(" ");

/** Folders shown per level before "show more". */
const SHOWN = 100;

export type TreeLocation = { repo?: string; folder: string };

/** What the "…" menu of a repository or folder node needs. */
export type TreeActions = {
  onChanged: (change: ItemChange) => void;
  onNotice: (message: string) => void;
  /** Open a repository root or folder with its details pane. */
  onDetails: (repo: string, path: string) => void;
};

type Props = {
  groups: RepoGroup[];
  location: TreeLocation;
  onOpen: (repo: string, folder: string) => void;
  /** The trash can, when it exists. */
  trash?: { label: string };
  /** Whether the server counts files and bytes (otherwise no figures are shown). */
  counted: boolean;
  /** The order of the folders below a repository (the groups come ordered). */
  sort: Sort;
  /** The nodes' actions menu (none without). */
  actions?: TreeActions;
};

const figuresText = (files: number | undefined, bytes: number | undefined, locale: string) =>
  files === undefined ? "" : `${files.toLocaleString(locale)} · ${formatBytes(bytes ?? 0)}`;

export function RepoTree({ groups, location, onOpen, trash, counted, sort, actions }: Props) {
  const { t, locale } = useI18n();
  const [closedGroups, setClosedGroups] = useState<Set<string>>(() => new Set([EMPTY_GROUP]));
  const toggleGroup = (id: string) =>
    setClosedGroups((s) => {
      const n = new Set(s);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });
  // The group of the open repository stays open.
  const openGroup = groups.find((g) => g.repos.some((r) => r.repo.key === location.repo))?.id;

  return (
    <nav aria-label={t("artifacts.sources")} className="flex flex-col gap-0.5 p-1.5 text-[13px]">
      {groups.map((g) => {
        const closed = closedGroups.has(g.id) && g.id !== openGroup;
        const headId = `ar-tree-group-${g.id}`;
        return (
          <section key={g.id} aria-labelledby={headId}>
            <button
              type="button"
              id={headId}
              aria-expanded={!closed}
              onClick={() => toggleGroup(g.id)}
              className="flex w-full items-center gap-1 rounded px-1.5 pb-0.5 pt-2 text-left text-[11px] font-medium uppercase tracking-wide text-muted-foreground hover:text-foreground"
            >
              {closed ? <ChevronRight aria-hidden className="size-3" /> : <ChevronDown aria-hidden className="size-3" />}
              <span className="flex-1 truncate">{g.label}</span>
              <span className="tabular-nums normal-case">
                {g.id === EMPTY_GROUP || !counted || !g.counted
                  ? g.repos.length
                  : sort.key === "files"
                    ? g.files.toLocaleString(locale)
                    : formatBytes(g.bytes)}
              </span>
            </button>
            {closed ? null : (
              <ul role="list" className="flex flex-col">
                {g.repos.map((e) => (
                  <RepoNode key={e.repo.key} entry={e} location={location} onOpen={onOpen} counted={counted} locale={locale} sort={sort} actions={actions} />
                ))}
              </ul>
            )}
          </section>
        );
      })}
      {trash ? (
        <button
          type="button"
          onClick={() => onOpen(TRASH_REPO, "")}
          aria-current={location.repo === TRASH_REPO ? "page" : undefined}
          className={cn(
            "mt-2 flex items-center gap-2 rounded px-2 py-1 text-left hover:bg-accent/60",
            location.repo === TRASH_REPO && "bg-accent text-accent-foreground",
          )}
        >
          <Trash2 aria-hidden className="size-4 text-muted-foreground" />
          {trash.label}
        </button>
      ) : null}
    </nav>
  );
}

function RepoNode({
  entry,
  location,
  onOpen,
  counted,
  locale,
  sort,
  actions,
}: {
  entry: RepoEntry;
  location: TreeLocation;
  onOpen: Props["onOpen"];
  counted: boolean;
  locale: string;
  sort: Sort;
  actions?: TreeActions;
}) {
  const { t } = useI18n();
  const key = entry.repo.key;
  const here = location.repo === key;
  // Open while browsed, until the user folds it.
  const [manual, setManual] = useState<boolean>();
  const open = manual ?? here;
  const empty = isEmptyRepo(entry);
  return (
    <li>
      <Line
        depth={0}
        open={open}
        canOpen={!empty}
        onToggle={() => setManual(!open)}
        onSelect={() => onOpen(key, "")}
        selected={here && !location.folder}
        icon={createElement(packageIcon(entry.repo.packageType), { "aria-hidden": true, className: "size-4 shrink-0 text-muted-foreground" })}
        label={key}
        badge={entry.cls === "local" ? undefined : t(`artifacts.class.${entry.cls}` as MessageKey)}
        meta={counted ? figuresText(entry.figures?.files, entry.figures?.bytes, locale) : ""}
        muted={empty}
        menu={
          actions ? (
            <ItemMenu
              repo={entry.repo}
              path=""
              isFile={false}
              onChanged={actions.onChanged}
              onNotice={actions.onNotice}
              onDetails={() => actions.onDetails(key, "")}
            />
          ) : null
        }
      />
      {open && !empty ? (
        <Children repo={entry} folder="" depth={1} location={location} onOpen={onOpen} counted={counted} locale={locale} sort={sort} actions={actions} />
      ) : null}
    </li>
  );
}

function Children({
  repo,
  folder,
  depth,
  location,
  onOpen,
  counted,
  locale,
  sort,
  actions,
}: {
  repo: RepoEntry;
  folder: string;
  depth: number;
  location: TreeLocation;
  onOpen: Props["onOpen"];
  counted: boolean;
  locale: string;
  sort: Sort;
  actions?: TreeActions;
}) {
  const { t } = useI18n();
  const key = repo.repo.key;
  // The rollup holds the folders of stored files; a virtual repository (or a
  // server without the rollup) is listed instead.
  const useRollup = counted && repo.cls !== "virtual" && (repo.figures?.files ?? 0) > 0;
  const figures = useQuery(folderFigures(key, folder, useRollup));
  const listing = useQuery({
    ...folderListing(key, repo.cls === "remote", folder, t("artifacts.listTimeout", { seconds: "45" })),
    enabled: !useRollup,
  });
  const [limit, setLimit] = useState(SHOWN);

  const folders: { name: string; files?: number; bytes?: number; modified?: string }[] = (
    useRollup
      ? (figures.data?.children ?? []).map((c) => ({ name: c.name, files: c.files, bytes: c.bytes, modified: c.modified }))
      : (listing.data ?? [])
          .filter((e) => e.folder)
          .map((e) => ({ name: e.uri.replace(/^\/+|\/+$/g, "").split("/").pop() ?? e.uri }))
  ).sort(compareBy(sort));
  const pending = useRollup ? figures.isPending : listing.isPending;
  const failed = useRollup ? figures.isError : listing.isError;

  if (pending) {
    return (
      <p className="py-0.5 text-xs text-muted-foreground" style={{ paddingLeft: indent(depth) }}>
        {t("artifacts.tree.loading")}
      </p>
    );
  }
  if (failed) {
    return (
      <p className="py-0.5 text-xs text-destructive" style={{ paddingLeft: indent(depth) }}>
        {t("artifacts.tree.error")}
      </p>
    );
  }
  if (folders.length === 0) return null;
  return (
    <ul role="list" className="flex flex-col">
      {folders.slice(0, limit).map((f) => {
        const path = folder ? `${folder}/${f.name}` : f.name;
        return (
          <FolderNode
            key={path}
            repo={repo}
            path={path}
            name={f.name}
            meta={counted && f.files !== undefined ? figuresText(f.files, f.bytes, locale) : ""}
            depth={depth}
            location={location}
            onOpen={onOpen}
            counted={counted}
            locale={locale}
            sort={sort}
            actions={actions}
          />
        );
      })}
      {folders.length > limit ? (
        <li>
          <button
            type="button"
            onClick={() => setLimit((l) => l + SHOWN * 5)}
            className="py-0.5 text-left text-xs text-muted-foreground hover:text-foreground hover:underline"
            style={{ paddingLeft: indent(depth) + 14 }}
          >
            {t("artifacts.tree.more", { count: (folders.length - limit).toLocaleString(locale) })}
          </button>
        </li>
      ) : null}
    </ul>
  );
}

function FolderNode({
  repo,
  path,
  name,
  meta,
  depth,
  location,
  onOpen,
  counted,
  locale,
  sort,
  actions,
}: {
  repo: RepoEntry;
  path: string;
  name: string;
  meta: string;
  depth: number;
  location: TreeLocation;
  onOpen: Props["onOpen"];
  counted: boolean;
  locale: string;
  sort: Sort;
  actions?: TreeActions;
}) {
  const here = location.repo === repo.repo.key;
  const onPath = here && (location.folder === path || location.folder.startsWith(`${path}/`));
  // Open while a folder below it is browsed, until the user folds it.
  const [manual, setManual] = useState<boolean>();
  const open = manual ?? (onPath && location.folder !== path);
  return (
    <li>
      <Line
        depth={depth}
        open={open}
        canOpen
        onToggle={() => setManual(!open)}
        onSelect={() => onOpen(repo.repo.key, path)}
        selected={here && location.folder === path}
        icon={<Folder aria-hidden className="size-4 shrink-0 text-muted-foreground" />}
        label={name}
        meta={meta}
        menu={
          actions ? (
            <ItemMenu
              repo={repo.repo}
              path={path}
              isFile={false}
              onChanged={actions.onChanged}
              onNotice={actions.onNotice}
              onDetails={() => actions.onDetails(repo.repo.key, path)}
            />
          ) : null
        }
      />
      {open ? (
        <Children repo={repo} folder={path} depth={depth + 1} location={location} onOpen={onOpen} counted={counted} locale={locale} sort={sort} actions={actions} />
      ) : null}
    </li>
  );
}

const indent = (depth: number) => 4 + depth * 14;

function Line({
  depth,
  open,
  canOpen,
  onToggle,
  onSelect,
  selected,
  icon,
  label,
  badge,
  meta,
  muted,
  menu,
}: {
  depth: number;
  open: boolean;
  canOpen: boolean;
  onToggle: () => void;
  onSelect: () => void;
  selected: boolean;
  icon: React.ReactNode;
  label: string;
  badge?: string;
  meta: string;
  muted?: boolean;
  /** The node's actions menu, shown on hover or focus. */
  menu?: React.ReactNode;
}) {
  const { t } = useI18n();
  return (
    <div
      className={cn(
        "group flex items-center gap-1 rounded pr-1.5 hover:bg-accent/60",
        selected && "bg-accent text-accent-foreground",
        muted && !selected && "opacity-55",
      )}
      style={{ paddingLeft: indent(depth) }}
    >
      {canOpen ? (
        <button
          type="button"
          aria-expanded={open}
          aria-label={t(open ? "artifacts.tree.collapse" : "artifacts.tree.expand", { name: label })}
          onClick={onToggle}
          className="grid size-4 shrink-0 place-items-center rounded text-muted-foreground hover:text-foreground"
        >
          {open ? <ChevronDown aria-hidden className="size-3.5" /> : <ChevronRight aria-hidden className="size-3.5" />}
        </button>
      ) : (
        <span className="size-4 shrink-0" />
      )}
      <button
        type="button"
        onClick={onSelect}
        aria-current={selected ? "page" : undefined}
        className="flex min-w-0 flex-1 items-center gap-1.5 py-1 text-left"
      >
        {icon}
        <span className="min-w-0 flex-1 truncate">
          {label}
          {badge ? (
            <span className="ml-1.5 rounded-full border px-1.5 text-[10px] font-normal text-muted-foreground">{badge}</span>
          ) : null}
        </span>
        {meta ? <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">{meta}</span> : null}
      </button>
      {menu ? (
        <span className="shrink-0 opacity-0 focus-within:opacity-100 group-hover:opacity-100 [&:has([data-state=open])]:opacity-100">
          {menu}
        </span>
      ) : null}
    </div>
  );
}
