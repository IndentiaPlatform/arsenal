/**
 * **Shared repositories** tab of `/admin/projects/:key/shared` (task 6.3):
 * repositories other projects share into this one, with the owner, the
 * sharing date, the permission and whether a remote is internal; **Stop
 * sharing** per row. The project's own repositories have Project sharing and
 * Remove from project on the Storage tab.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Unlink } from "lucide-react";
import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { DataTable } from "@indentia/ui/ops/data";
import { SearchField } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { queries } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { projectPath } from "./ProjectsPage";
import { matchesShared, repoKindOf, type SharedRepo } from "./sharing";
import { UnshareRepositoryDialog } from "./SharingDialogs";
import { KIND_KEYS } from "./UnassignedRepositories";

const dash = <span className="text-muted-foreground">—</span>;

export function SharedRepositories({ projectKey, onStatus }: { projectKey: string; onStatus: (message: string) => void }) {
  const { t, locale } = useI18n();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const list = useQuery(queries.projectShared(projectKey));
  const rows = list.data ?? [];
  const shown = rows.filter((r) => matchesShared(r, q));
  const [unsharing, setUnsharing] = useState<string>();

  const setQ = (value: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set("q", value);
        else p.delete("q");
        return p;
      },
      { replace: true },
    );

  const columns = useMemo<ColumnDef<SharedRepo, unknown>[]>(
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
      {
        id: "type",
        accessorKey: "type",
        header: t("projects.storage.col.type"),
        cell: ({ row }) => {
          const k = repoKindOf(row.original.type);
          return k ? t(KIND_KEYS[k]) : row.original.type || dash;
        },
      },
      { id: "packageType", accessorKey: "packageType", header: t("projects.storage.col.packageType"), cell: ({ row }) => row.original.packageType || dash },
      {
        id: "owner",
        accessorFn: (r) => r.owner ?? "",
        header: t("sharing.col.owner"),
        cell: ({ row }) =>
          row.original.owner ? (
            <Link to={projectPath(row.original.owner)} className="font-mono text-xs underline-offset-4 hover:underline">
              {row.original.owner}
            </Link>
          ) : (
            dash
          ),
      },
      {
        id: "sharedAt",
        accessorFn: (r) => r.sharedAt ?? "",
        header: t("sharing.col.sharedAt"),
        cell: ({ row }) => (row.original.sharedAt ? formatDate(row.original.sharedAt, locale) : dash),
      },
      {
        id: "permission",
        accessorFn: (r) => r.permission ?? "",
        header: t("sharing.col.permission"),
        cell: ({ row }) =>
          row.original.permission ? (
            <Badge variant="outline">{t(row.original.permission === "read" ? "sharing.permission.read" : "sharing.permission.annotate")}</Badge>
          ) : (
            dash
          ),
      },
      {
        id: "internalRemote",
        accessorFn: (r) => (r.internalRemote ? 1 : 0),
        header: t("sharing.col.internalRemote"),
        cell: ({ row }) =>
          row.original.internalRemote ? <Badge variant="secondary">{t("sharing.internalRemote.yes")}</Badge> : t("sharing.internalRemote.no"),
      },
      {
        id: "actions",
        enableSorting: false,
        header: () => <span className="sr-only">{t("users.col.actions")}</span>,
        cell: ({ row }) => (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label={t("sharing.unshare.for", { repo: row.original.key })}
            onClick={() => setUnsharing(row.original.key)}
          >
            <Unlink aria-hidden="true" />
            {t("sharing.action.unshare")}
          </Button>
        ),
      },
    ],
    [t, locale],
  );

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (rows.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("sharing.shared.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("sharing.shared.empty.description")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  } else if (shown.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("sharing.shared.noMatch")}</EmptyTitle>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" size="sm" onClick={() => setQ("")}>
            {t("projects.search.clear")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else {
    body = (
      <section aria-label={t("sharing.shared.list")}>
        <DataTable columns={columns} data={shown} getRowId={(r) => r.key} maxHeight="70vh" emptyLabel={t("sharing.shared.noMatch")} />
      </section>
    );
  }

  return (
    <div className="flex flex-col gap-4">
      <p className="text-sm text-muted-foreground">{t("sharing.shared.description")}</p>
      {rows.length ? (
        <div className="flex flex-wrap items-end gap-3">
          <SearchField
            id="shared-q"
            label={t("sharing.shared.search")}
            placeholder={t("sharing.shared.search.placeholder")}
            value={q}
            onChange={(e) => setQ(e.target.value)}
            className="min-w-64 flex-1"
          />
          <span className="text-xs text-muted-foreground" aria-live="polite">
            {q.trim() ? t("projects.count.filtered", { shown: shown.length, total: rows.length }) : t("sharing.shared.count", { total: rows.length })}
          </span>
        </div>
      ) : null}
      {body}
      {unsharing ? <UnshareRepositoryDialog repo={unsharing} project={projectKey} onClose={() => setUnsharing(undefined)} onDone={onStatus} /> : null}
    </div>
  );
}
