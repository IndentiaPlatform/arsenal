/**
 * **Unassigned** tab of `/admin/projects/unassigned` (task 6.3): repositories
 * without a project, by kind (`?type=`: local, remote, virtual, federated,
 * release bundles), each with **Assign to project**.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { FolderInput } from "lucide-react";
import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { formatBytes } from "@indentia/ui/file-browser";
import { DataTable } from "@indentia/ui/ops/data";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { ToggleGroup, ToggleGroupItem } from "@indentia/ui/primitives/toggle-group";
import { queries } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { RepoUsage } from "./model";
import { UsageNotes } from "./ProjectsPage";
import { isRepoKind, REPO_KINDS, repoKindOf, unassignedCounts, unassignedRepos, type RepoKind } from "./sharing";
import { AssignRepositoryDialog } from "./SharingDialogs";

export const KIND_KEYS = {
  local: "sharing.kind.local",
  remote: "sharing.kind.remote",
  virtual: "sharing.kind.virtual",
  federated: "sharing.kind.federated",
  releaseBundles: "sharing.kind.releaseBundles",
} as const;

export function UnassignedRepositories({ onStatus }: { onStatus: (message: string) => void }) {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const raw = params.get("type");
  const kind: RepoKind | undefined = isRepoKind(raw) ? raw : undefined;
  const usage = useQuery(queries.projectRepositories());
  const rows = useMemo(() => unassignedRepos(usage.data, kind), [usage.data, kind]);
  const counts = useMemo(() => unassignedCounts(usage.data), [usage.data]);
  const [assigning, setAssigning] = useState<string>();

  const setKind = (v: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (isRepoKind(v)) p.set("type", v);
        else p.delete("type");
        return p;
      },
      { replace: true },
    );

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
      {
        id: "type",
        accessorKey: "type",
        header: t("projects.storage.col.type"),
        cell: ({ row }) => {
          const k = repoKindOf(row.original.type);
          return <Badge variant="outline">{k ? t(KIND_KEYS[k]) : row.original.type || "—"}</Badge>;
        },
      },
      { id: "packageType", accessorKey: "packageType", header: t("projects.storage.col.packageType"), cell: ({ row }) => row.original.packageType || "—" },
      {
        id: "bytes",
        accessorFn: (r) => r.bytes ?? -1,
        header: t("projects.storage.col.size"),
        cell: ({ row }) => <span className="tabular-nums">{row.original.bytes === undefined ? "—" : formatBytes(row.original.bytes)}</span>,
      },
      {
        id: "actions",
        enableSorting: false,
        header: () => <span className="sr-only">{t("users.col.actions")}</span>,
        cell: ({ row }) => (
          <Button
            type="button"
            variant="outline"
            size="sm"
            aria-label={t("sharing.assign.for", { repo: row.original.key })}
            onClick={() => setAssigning(row.original.key)}
          >
            <FolderInput aria-hidden="true" />
            {t("sharing.action.assign")}
          </Button>
        ),
      },
    ],
    [t],
  );

  let body;
  if (usage.isPending) body = <Loading />;
  else if (usage.isError) body = <ErrorState error={usage.error} onRetry={() => void usage.refetch()} />;
  else if (rows.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{kind ? t("sharing.unassigned.emptyKind.title", { kind: t(KIND_KEYS[kind]) }) : t("sharing.unassigned.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("sharing.unassigned.empty.description")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  } else {
    body = (
      <section aria-label={t("sharing.unassigned.list")}>
        <DataTable columns={columns} data={rows} getRowId={(r) => r.key} maxHeight="70vh" emptyLabel={t("sharing.unassigned.empty.title")} />
      </section>
    );
  }

  return (
    <div className="flex flex-col gap-4">
      <p className="text-sm text-muted-foreground">{t("sharing.unassigned.description")}</p>
      <div className="flex flex-wrap items-center gap-3">
        <ToggleGroup type="single" variant="outline" value={kind ?? "all"} onValueChange={(v) => (v ? setKind(v) : null)} aria-label={t("sharing.kind")}>
          {(["all", ...REPO_KINDS] as const).map((k) => (
            <ToggleGroupItem key={k} value={k}>
              {k === "all" ? t("sharing.kind.all") : t(KIND_KEYS[k])}
              {usage.isSuccess ? <span className="tabular-nums text-muted-foreground">{counts[k]}</span> : null}
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
      </div>
      {usage.isSuccess ? <UsageNotes usage={usage} /> : null}
      {body}
      {assigning ? <AssignRepositoryDialog repo={assigning} onClose={() => setAssigning(undefined)} onDone={onStatus} /> : null}
    </div>
  );
}
