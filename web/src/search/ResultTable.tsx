/**
 * Shared parts of the artifact result pages (tasks 4.1 and 4.2): the empty
 * box, the repository filter over the header project, and the paged results
 * table with open-in-the-tree and download actions.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Download, FolderTree } from "lucide-react";
import type { ReactNode } from "react";
import { Link, useSearchParams } from "react-router";
import { formatBytes } from "@indentia/ui/file-browser";
import { DataTable, type FilterDef } from "@indentia/ui/ops/data";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { artifactoryPaths, buildUrl, queries } from "../api";
import { withScope } from "../app/scope";
import { artifactsUrl } from "../artifacts/paths";
import { PagePagination } from "../components/PagePagination";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { pageCount, PAGE_SIZE, parsePage, searchScope, type ArtifactRow } from "./artifactSearch";
import { pushRecent } from "./recent";

/** Row actions show on hover of the row, and always for keyboard focus and touch screens. */
const HOVER_ACTIONS =
  "flex justify-end gap-1 opacity-0 transition-opacity [tr:hover_&]:opacity-100 focus-within:opacity-100 [@media(hover:none)]:opacity-100";

export function EmptyBox({ title, description, action }: { title: string; description: string; action?: ReactNode }) {
  return (
    <Empty className="border">
      <EmptyHeader>
        <EmptyTitle>{title}</EmptyTitle>
        <EmptyDescription>{description}</EmptyDescription>
      </EmptyHeader>
      {action ? <EmptyContent>{action}</EmptyContent> : null}
    </Empty>
  );
}

/**
 * Repository filter (`?repo=`) and the repositories of the header project:
 * the scope a search covers and whether it is known yet.
 */
export function useSearchRepos(project?: string) {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const repo = params.get("repo") || undefined;
  const repos = useQuery(queries.repositories(project ? { project } : {}));
  const projectRepos = project ? repos.data?.items.map((r) => r.key) : undefined;
  const setRepo = (value: string | undefined) => {
    const p = new URLSearchParams(params);
    if (value) p.set("repo", value);
    else p.delete("repo");
    p.delete("page");
    setParams(p);
  };
  const keys = (repos.data?.items ?? []).map((r) => r.key).sort((a, b) => a.localeCompare(b));
  if (repo && !keys.includes(repo)) keys.unshift(repo);
  const filters: FilterDef[] = [{ id: "repo", label: t("search.filter.repo"), value: repo, options: keys.map((k) => ({ value: k, label: k })) }];
  return {
    repo,
    repos,
    setRepo,
    filters,
    // Within a project the search waits for its repositories; unscoped it runs at once.
    scopeReady: !project || repos.isSuccess,
    scope: searchScope(repo, projectRepos),
  };
}

/** Extra column after the modified date (archive entry, mismatched checksum, last download). */
export type DetailColumn = { header: string; cell: (row: ArtifactRow) => ReactNode };

export function ArtifactResultTable({ rows, project, note, detail }: { rows: ArtifactRow[]; project?: string; note?: string; detail?: DetailColumn }) {
  const { t, locale } = useI18n();
  const [params] = useSearchParams();
  const open = (r: ArtifactRow) => pushRecent({ kind: "item", type: "artifacts", label: r.name, to: artifactsUrl(r.repo, r.path, false) });
  const columns: ColumnDef<ArtifactRow>[] = [
    {
      id: "name",
      header: t("search.col.name"),
      enableSorting: false,
      cell: ({ row }) => (
        <Link className="font-medium text-primary hover:underline" to={withScope(artifactsUrl(row.original.repo, row.original.path, false), project)} onClick={() => open(row.original)}>
          {row.original.name}
        </Link>
      ),
    },
    { id: "path", header: t("search.col.path"), enableSorting: false, cell: ({ row }) => <span className="break-all text-muted-foreground">{row.original.folder || "/"}</span> },
    { id: "repo", header: t("search.col.repository"), enableSorting: false, cell: ({ row }) => row.original.repo },
    {
      id: "size",
      header: t("search.col.size"),
      enableSorting: false,
      meta: { align: "right" },
      cell: ({ row }) => <span className="whitespace-nowrap">{row.original.size !== undefined ? formatBytes(row.original.size) : "—"}</span>,
    },
    {
      id: "modified",
      header: t("search.col.modified"),
      enableSorting: false,
      cell: ({ row }) => <span className="whitespace-nowrap">{formatDate(row.original.modified, locale)}</span>,
    },
    ...(detail ? [{ id: "detail", header: detail.header, enableSorting: false, cell: ({ row }) => detail.cell(row.original) } satisfies ColumnDef<ArtifactRow>] : []),
    {
      id: "actions",
      header: () => <span className="sr-only">{t("search.col.actions")}</span>,
      enableSorting: false,
      cell: ({ row }) => (
        <div className={HOVER_ACTIONS}>
          <Button asChild variant="ghost" size="icon-xs">
            <Link
              to={withScope(artifactsUrl(row.original.repo, row.original.path, false), project)}
              aria-label={t("search.action.open", { name: row.original.name })}
              title={t("search.action.open", { name: row.original.name })}
              onClick={() => open(row.original)}
            >
              <FolderTree aria-hidden="true" />
            </Link>
          </Button>
          <Button asChild variant="ghost" size="icon-xs">
            <a
              href={buildUrl(artifactoryPaths.file(row.original.repo, row.original.path))}
              download={row.original.name}
              aria-label={t("search.action.download", { name: row.original.name })}
              title={t("search.action.download", { name: row.original.name })}
            >
              <Download aria-hidden="true" />
            </a>
          </Button>
        </div>
      ),
    },
  ];

  const pages = pageCount(rows.length);
  const page = parsePage(params.get("page"), pages);
  const from = (page - 1) * PAGE_SIZE;
  const shown = rows.slice(from, from + PAGE_SIZE);
  return (
    <section aria-label={t("search.results")} className="flex flex-col gap-2">
      <p className="text-sm text-muted-foreground" aria-live="polite">
        {pages > 1 ? t("search.range", { from: from + 1, to: from + shown.length, count: rows.length }) : t("search.count", { count: rows.length })}
        {note ? ` · ${note}` : ""}
      </p>
      <DataTable columns={columns} data={shown} getRowId={(r) => r.id} emptyLabel={t("search.noResults")} />
      <PagePagination page={page} pages={pages} label={t("search.pagination")} />
    </section>
  );
}
