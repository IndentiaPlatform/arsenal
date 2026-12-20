/**
 * Tree layout of `/admin/repositories`: files, size and stored bytes per
 * package type, repository and folder, from the server's cached storage
 * rollup. The figures can be a few minutes old; the footer says when they
 * were counted and offers a recount.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { createElement, useMemo } from "react";
import { Link } from "react-router";
import { formatBytes } from "@indentia/ui/file-browser";
import { TreeTable, type TreeTableNode } from "@indentia/ui/ops/data";
import { KpiStrip } from "@indentia/ui/ops/kpi";
import { Button } from "@indentia/ui/primitives/button";
import { artifactory, queries } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { packageIcon } from "../artifacts/adapter";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { RepoRow } from "./model";
import { storageTreeRows, storageTreeTotals, type TreeRow } from "./storageTree";

export function StorageTreeView({ rows }: { rows: RepoRow[] }) {
  const { t, locale } = useI18n();
  const [project] = useProjectScope();
  const client = useQueryClient();
  const options = queries.storageTree();
  const tree = useQuery(options);
  const recount = useMutation({
    mutationFn: () => artifactory.storageTree({ ...queries.STORAGE_TREE, refresh: true }),
    onSuccess: (data) => client.setQueryData(options.queryKey, data),
  });
  const nodes = useMemo(() => (tree.data ? storageTreeRows(rows, tree.data.repositories ?? []) : []), [rows, tree.data]);

  if (tree.isPending) return <Loading />;
  if (tree.isError) return <ErrorState error={tree.error} onRetry={() => void tree.refetch()} />;

  const count = (n?: number) => (n === undefined ? "—" : n.toLocaleString(locale));
  const size = (n?: number) => (n === undefined ? "—" : formatBytes(n));
  const label = (r: TreeRow) => {
    switch (r.kind) {
      case "type":
        return (
          <span className="flex items-center gap-2">
            {createElement(packageIcon(r.name), { "aria-hidden": true, className: "size-4 shrink-0 text-muted-foreground" })}
            {r.name}
          </span>
        );
      case "repo":
        return (
          <Link className="text-primary hover:underline" to={withScope(`/artifacts/${encodeURIComponent(r.name)}/`, project)}>
            {r.name}
          </Link>
        );
      case "more":
        return <span className="font-normal italic text-muted-foreground">{t("repos.tree.more", { count: count(r.more) })}</span>;
      default:
        return r.name;
    }
  };
  const toNode = (r: TreeRow): TreeTableNode => ({
    id: r.id,
    cells: [label(r), count(r.files), size(r.bytes), r.kind === "type" ? "" : size(r.stored)],
    children: r.children?.map(toNode),
  });
  const totals = storageTreeTotals(nodes);
  const data = tree.data;
  const at = new Date(data.computedAt).toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" });

  return (
    <section aria-label={t("repos.tree.label")} className="flex flex-col gap-3">
      <KpiStrip
        dense
        metrics={[
          { id: "repos", label: t("repos.tree.kpi.repos"), value: count(totals.repos) },
          { id: "files", label: t("repos.col.files"), value: count(totals.files) },
          { id: "size", label: t("repos.col.size"), value: size(totals.bytes), subtitle: t("repos.tree.kpi.sizeHint") },
          { id: "stored", label: t("repos.col.stored"), value: size(totals.stored), subtitle: t("repos.tree.kpi.storedHint") },
        ]}
      />
      <TreeTable
        columns={[
          { id: "name", label: t("repos.col.key") },
          { id: "files", label: t("repos.col.files"), align: "right", width: "8rem" },
          { id: "size", label: t("repos.col.size"), align: "right", width: "8rem" },
          { id: "stored", label: t("repos.col.stored"), align: "right", width: "8rem" },
        ]}
        nodes={nodes.map(toNode)}
        defaultExpandedIds={nodes.map((n) => n.id)}
      />
      <p className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground" aria-live="polite">
        <span>
          {t(data.refreshing || recount.isPending ? "repos.tree.counting" : "repos.tree.counted", {
            time: at,
            files: count(data.rows),
            seconds: (data.elapsedMs / 1000).toLocaleString(locale, { maximumFractionDigits: 1 }),
          })}
        </span>
        <Button variant="link" size="sm" className="h-auto p-0 text-xs" disabled={recount.isPending} onClick={() => recount.mutate()}>
          {t("repos.tree.recount")}
        </Button>
      </p>
    </section>
  );
}
