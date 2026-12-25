/**
 * Search hits of the artifact browser when the search looks beyond the open
 * folder: the open repository or every repository in scope. Same query
 * syntax as the header search (a name with `*` / `?`, or `repo:path`).
 */
import { useQuery } from "@tanstack/react-query";
import { File } from "lucide-react";
import { formatBytes } from "@indentia/ui/file-browser";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { queries, type RepositorySummary } from "../../api";
import { ErrorState, Loading } from "../../components/State";
import { useI18n } from "../../i18n/i18n";
import type { ItemChange } from "../actions/ItemActions";
import { ItemMenu } from "../actions/ItemMenu";

/** Hits listed at most. */
const SHOWN = 200;

export function SearchResults({
  q,
  repos,
  onOpen,
  repoOf,
  onChanged,
  onNotice,
  onShowFolder,
}: {
  q: string;
  /** Repositories searched; `undefined` is every one. */
  repos: string[] | undefined;
  onOpen: (repo: string, path: string) => void;
  /** The repository of a hit, for its actions (none for a repository out of view). */
  repoOf: (key: string) => RepositorySummary | undefined;
  onChanged: (change: ItemChange) => void;
  onNotice: (message: string) => void;
  /** Open the folder holding a hit. */
  onShowFolder: (repo: string, path: string) => void;
}) {
  const { t, locale } = useI18n();
  const search = useQuery(queries.artifactSearch(q, repos));
  if (search.isPending) return <Loading />;
  if (search.isError) return <ErrorState error={search.error} onRetry={() => void search.refetch()} />;
  const outcome = search.data;
  if (outcome.status !== "ok") {
    return (
      <p className="px-3 py-6 text-center text-sm text-muted-foreground">
        {t(outcome.status === "needsRepository" ? "artifacts.search.needsRepo" : "artifacts.search.outOfScope")}
      </p>
    );
  }
  const rows = outcome.rows;
  return (
    <section aria-label={t("artifacts.search.results")} className="flex flex-col gap-2">
      <p className="text-xs text-muted-foreground" aria-live="polite">
        {rows.length > SHOWN
          ? t("artifacts.search.countCapped", { shown: SHOWN, count: rows.length.toLocaleString(locale) })
          : t("artifacts.search.count", { count: rows.length.toLocaleString(locale) })}
      </p>
      {rows.length === 0 ? (
        <p className="px-3 py-6 text-center text-sm text-muted-foreground">{t("artifacts.search.none", { q })}</p>
      ) : (
        <Table className="text-[13px]">
          <TableHeader>
            <TableRow>
              <TableHead>{t("artifacts.col.name")}</TableHead>
              <TableHead>{t("artifacts.col.location")}</TableHead>
              <TableHead className="text-right">{t("artifacts.col.size")}</TableHead>
              <TableHead>{t("artifacts.col.modified")}</TableHead>
              <TableHead className="w-8">
                <span className="sr-only">{t("artifacts.col.actions")}</span>
              </TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.slice(0, SHOWN).map((r) => (
              <TableRow key={r.id} className="cursor-pointer" onClick={() => onOpen(r.repo, r.path)}>
                <TableCell className="max-w-0 w-[35%]">
                  <button
                    type="button"
                    className="flex w-full min-w-0 items-center gap-2 text-left hover:underline"
                    onClick={(e) => {
                      e.stopPropagation();
                      onOpen(r.repo, r.path);
                    }}
                  >
                    <File aria-hidden className="size-4 shrink-0 text-muted-foreground" />
                    <span className="truncate">{r.name}</span>
                  </button>
                </TableCell>
                <TableCell className="max-w-0 truncate text-muted-foreground">{r.folder ? `${r.repo}/${r.folder}` : r.repo}</TableCell>
                <TableCell className="text-right tabular-nums">{r.size === undefined ? "—" : formatBytes(r.size)}</TableCell>
                <TableCell className="whitespace-nowrap text-muted-foreground">
                  {r.modified ? new Date(r.modified).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" }) : "—"}
                </TableCell>
                <TableCell onClick={(e) => e.stopPropagation()}>
                  {repoOf(r.repo) ? (
                    <ItemMenu
                      repo={repoOf(r.repo)!}
                      path={r.path}
                      isFile
                      onChanged={onChanged}
                      onNotice={onNotice}
                      onDetails={() => onOpen(r.repo, r.path)}
                      onShowFolder={() => onShowFolder(r.repo, r.path)}
                    />
                  ) : null}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
    </section>
  );
}
