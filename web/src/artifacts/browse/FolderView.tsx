/**
 * Centre pane of the artifact browser: the open folder's key figures (files,
 * sub-folders, size, stored size, latest change) and its contents as a
 * sortable table with each entry's file count, size, share of the folder and
 * date. A remote says it lists only what it has cached; an empty folder says
 * why it is empty.
 */
import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowDown, ArrowUp, Download, File, Folder } from "lucide-react";
import { formatBytes } from "@indentia/ui/file-browser";
import { KpiStrip } from "@indentia/ui/ops/kpi";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { artifactoryPaths, buildUrl, type RepositorySummary } from "../../api";
import { ErrorState, Loading } from "../../components/State";
import { useI18n } from "../../i18n/i18n";
import { wildcardMatcher } from "../../search/model";
import { repoClass } from "../adapter";
import type { ItemChange } from "../actions/ItemActions";
import { ItemMenu } from "../actions/ItemMenu";
import { defaultSort, folderRows, share, sortRows, type Figures, type Row, type Sort, type SortKey } from "./model";
import { folderFigures, folderListing, treeServed } from "./queries";

/** Rows rendered before "show all". */
const SHOWN = 500;

type Props = {
  repo: RepositorySummary;
  folder: string;
  /** The repository's own figures (from the repository list), used at its root. */
  repoFigures?: Figures;
  /** Folder filter (wildcards), from the search box in folder scope. */
  filter: string;
  selected?: string;
  onOpen: (path: string, folder: boolean) => void;
  /** An action on a row changed the repository (copy, move, delete). */
  onChanged: (change: ItemChange) => void;
  onNotice: (message: string) => void;
  /** Show a row in the details pane. */
  onDetails: (path: string, folder: boolean) => void;
};

export function FolderView({ repo, folder, repoFigures, filter, selected, onOpen, onChanged, onNotice, onDetails }: Props) {
  const { t, locale } = useI18n();
  const cls = repoClass(repo);
  const counted = treeServed() && cls !== "virtual";
  const listing = useQuery(folderListing(repo.key, cls === "remote", folder, t("artifacts.listTimeout", { seconds: "45" })));
  const figures = useQuery(folderFigures(repo.key, folder, counted && (repoFigures?.files ?? 1) > 0));
  const rows = useMemo(() => folderRows(folder, listing.data, figures.data), [folder, listing.data, figures.data]);
  const [sort, setSort] = useState<Sort | undefined>(undefined);
  const [all, setAll] = useState(false);
  const order = sort ?? defaultSort(rows);
  const shown = useMemo(() => {
    const match = filter.trim() ? wildcardMatcher(filter) : undefined;
    return sortRows(match ? rows.filter((r) => match(r.name)) : rows, order);
  }, [rows, filter, order]);

  const own: Figures | undefined = figures.data
    ? { files: figures.data.files, bytes: figures.data.bytes, stored: figures.data.stored, modified: figures.data.modified }
    : folder
      ? undefined
      : repoFigures;
  const date = (iso?: string) => (iso ? new Date(iso).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" }) : "—");
  const subFolders = rows.filter((r) => r.folder).length;
  const looseFiles = rows.length - subFolders;

  const head = (key: SortKey, label: string, align?: "right") => {
    const active = order.key === key;
    return (
      <TableHead
        className={align === "right" ? "text-right" : undefined}
        aria-sort={active ? (order.desc ? "descending" : "ascending") : "none"}
      >
        <button
          type="button"
          className={`inline-flex items-center gap-1 hover:text-foreground ${active ? "text-foreground" : ""}`}
          onClick={() => setSort({ key, desc: active ? !order.desc : key !== "name" })}
        >
          {label}
          {active ? order.desc ? <ArrowDown aria-hidden className="size-3" /> : <ArrowUp aria-hidden className="size-3" /> : null}
        </button>
      </TableHead>
    );
  };

  let body;
  if (listing.isPending) body = <Loading />;
  else if (listing.isError) body = <ErrorState error={listing.error} onRetry={() => void listing.refetch()} />;
  else if (rows.length === 0) body = <EmptyFolder repo={repo} folder={folder} />;
  else if (shown.length === 0) {
    body = (
      <p className="px-3 py-6 text-center text-sm text-muted-foreground">{t("artifacts.browse.noFilterMatch", { filter })}</p>
    );
  } else {
    const whole = own?.bytes;
    body = (
      <>
        <Table className="text-[13px]">
          <TableHeader>
            <TableRow>
              {head("name", t("artifacts.col.name"))}
              {head("files", t("artifacts.col.files"), "right")}
              {head("bytes", t("artifacts.col.size"), "right")}
              <TableHead className="w-28">{t("artifacts.col.share")}</TableHead>
              {head("modified", t("artifacts.col.modified"))}
              <TableHead className="w-16">
                <span className="sr-only">{t("artifacts.col.actions")}</span>
              </TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {(all ? shown : shown.slice(0, SHOWN)).map((r) => (
              <EntryRow
                key={r.path}
                row={r}
                repo={repo}
                selected={selected === r.path}
                pct={share(r.bytes, whole)}
                date={date(r.modified)}
                locale={locale}
                onOpen={onOpen}
                onChanged={onChanged}
                onNotice={onNotice}
                onDetails={onDetails}
              />
            ))}
          </TableBody>
        </Table>
        {!all && shown.length > SHOWN ? (
          <div className="p-2 text-center">
            <Button variant="outline" size="sm" onClick={() => setAll(true)}>
              {t("artifacts.browse.showAll", { count: shown.length.toLocaleString(locale) })}
            </Button>
          </div>
        ) : null}
      </>
    );
  }

  return (
    <div className="flex flex-col gap-3">
      <KpiStrip
        dense
        metrics={[
          {
            id: "files",
            label: t("artifacts.kpi.files"),
            value: own ? own.files.toLocaleString(locale) : looseFiles.toLocaleString(locale),
            subtitle: own ? t("artifacts.kpi.filesHint") : t("artifacts.kpi.filesHere"),
          },
          { id: "folders", label: t("artifacts.kpi.folders"), value: listing.data ? subFolders.toLocaleString(locale) : "—" },
          { id: "size", label: t("artifacts.kpi.size"), value: own ? formatBytes(own.bytes) : "—" },
          {
            id: "stored",
            label: t("artifacts.kpi.stored"),
            value: own ? formatBytes(own.stored) : "—",
            subtitle: t("artifacts.kpi.storedHint"),
          },
          { id: "modified", label: t("artifacts.kpi.modified"), value: own?.modified ? date(own.modified) : "—" },
        ]}
      />
      {cls === "remote" ? (
        <p className="rounded-md border border-dashed px-3 py-2 text-xs text-muted-foreground">
          {t("artifacts.browse.remoteNote", { url: repo.url ?? "—" })}
        </p>
      ) : null}
      {cls === "virtual" ? (
        <p className="rounded-md border border-dashed px-3 py-2 text-xs text-muted-foreground">
          {t("artifacts.browse.virtualNote")}
        </p>
      ) : null}
      {body}
    </div>
  );
}

function EntryRow({
  row,
  repo,
  selected,
  pct,
  date,
  locale,
  onOpen,
  onChanged,
  onNotice,
  onDetails,
}: {
  row: Row;
  repo: RepositorySummary;
  selected: boolean;
  pct: number;
  date: string;
  locale: string;
  onOpen: Props["onOpen"];
  onChanged: Props["onChanged"];
  onNotice: Props["onNotice"];
  onDetails: Props["onDetails"];
}) {
  const { t } = useI18n();
  const Icon = row.folder ? Folder : File;
  return (
    <TableRow
      data-state={selected ? "selected" : undefined}
      className="cursor-pointer"
      onClick={() => onOpen(row.path, row.folder)}
    >
      <TableCell className="max-w-0 w-[45%]">
        <button
          type="button"
          className="flex w-full min-w-0 items-center gap-2 text-left hover:underline"
          onClick={(e) => {
            e.stopPropagation();
            onOpen(row.path, row.folder);
          }}
        >
          <Icon aria-hidden className={`size-4 shrink-0 ${row.folder ? "text-primary" : "text-muted-foreground"}`} />
          <span className="truncate">{row.name}</span>
          {row.uncached ? (
            <span className="shrink-0 rounded-full border px-1.5 text-[10px] text-muted-foreground">
              {t("artifacts.browse.uncached")}
            </span>
          ) : null}
        </button>
      </TableCell>
      <TableCell className="text-right tabular-nums">
        {row.files === undefined ? "—" : row.files.toLocaleString(locale)}
      </TableCell>
      <TableCell className="text-right tabular-nums">{row.bytes === undefined ? "—" : formatBytes(row.bytes)}</TableCell>
      <TableCell>
        <div
          className="h-1.5 w-24 rounded-full bg-muted"
          role="meter"
          aria-label={t("artifacts.col.share")}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={Math.round(pct)}
        >
          <div className="h-full rounded-full bg-primary" style={{ width: `${pct}%` }} />
        </div>
      </TableCell>
      <TableCell className="whitespace-nowrap text-muted-foreground">{date}</TableCell>
      <TableCell onClick={(e) => e.stopPropagation()}>
        <div className="flex items-center justify-end gap-0.5">
          {row.folder || row.uncached ? null : (
            <a
              href={buildUrl(artifactoryPaths.file(repo.key, row.path))}
              download
              className="grid size-6 place-items-center rounded text-muted-foreground hover:bg-accent hover:text-foreground"
              aria-label={t("artifacts.browse.download", { name: row.name })}
            >
              <Download aria-hidden className="size-3.5" />
            </a>
          )}
          <ItemMenu
            repo={repo}
            path={row.path}
            isFile={!row.folder}
            uncached={row.uncached}
            onChanged={onChanged}
            onNotice={onNotice}
            onDetails={() => onDetails(row.path, row.folder)}
          />
        </div>
      </TableCell>
    </TableRow>
  );
}

function EmptyFolder({ repo, folder }: { repo: RepositorySummary; folder: string }) {
  const { t } = useI18n();
  const cls = repoClass(repo);
  const [title, description] =
    cls === "remote" && !folder
      ? [t("artifacts.browse.emptyRemote.title"), t("artifacts.browse.emptyRemote.description", { url: repo.url ?? "—" })]
      : cls === "virtual" && !folder
        ? [t("artifacts.browse.emptyVirtual.title"), t("artifacts.browse.emptyVirtual.description")]
        : [t("artifacts.browse.empty.title"), t("artifacts.browse.empty.description")];
  return (
    <Empty className="border">
      <EmptyHeader>
        <EmptyTitle>{title}</EmptyTitle>
        <EmptyDescription>{description}</EmptyDescription>
      </EmptyHeader>
    </Empty>
  );
}
