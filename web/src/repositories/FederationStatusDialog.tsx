/**
 * Federation status of one federated repository (task 3.5): fully replicated
 * and metadata-only counts, binary tasks in progress and failed, one row per
 * mirror, plus Full sync and Force full sync. Opened from the repository list
 * actions and from the Federation tab.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { RefreshCw } from "lucide-react";
import { useState } from "react";
import { DataTable } from "@indentia/ui/ops/data";
import { KpiStrip, StatusBadge } from "@indentia/ui/ops/kpi";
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
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { artifactory, queries, type FederationMirrorStatus } from "../api";
import { ErrorState, Loading, NotServed } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { formatLag, isCurrentMember, MIRROR_TONE, mirrorState } from "./federationModel";
import { useSiteBase } from "./useSiteBase";

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function FederationStatusDialog({ repoKey, onClose }: { repoKey: string; onClose: () => void }) {
  const { t, locale } = useI18n();
  const client = useQueryClient();
  const base = useSiteBase();
  const routed = served("GET /artifactory/api/v2/federation/status/repo/:p");
  const status = useQuery({ ...queries.federationStatus(repoKey), enabled: routed });
  const [confirmForce, setConfirmForce] = useState(false);
  const [done, setDone] = useState("");
  const sync = useMutation({
    mutationFn: (force: boolean) => artifactory.federationFullSync(repoKey, force),
    onSuccess: async (_r, force) => {
      setDone(t(force ? "fed.status.forceSync.done" : "fed.status.fullSync.done", { key: repoKey }));
      await client.invalidateQueries({ queryKey: queries.federationStatus(repoKey).queryKey });
    },
  });
  const n = (v: number | undefined) => (v ?? 0).toLocaleString(locale);

  const columns: ColumnDef<FederationMirrorStatus, unknown>[] = [
    {
      id: "url",
      accessorKey: "url",
      header: t("fed.status.col.mirror"),
      cell: ({ row }) => (
        <span className="flex flex-wrap items-center gap-2">
          <span className="font-mono text-xs break-all">{row.original.url}</span>
          {isCurrentMember(row.original.url, base) ? <Badge variant="secondary">{t("fed.member.current")}</Badge> : null}
        </span>
      ),
    },
    {
      id: "status",
      accessorFn: (r) => mirrorState(r.status),
      header: t("fed.status.col.status"),
      cell: ({ row }) => {
        const s = mirrorState(row.original.status);
        return <StatusBadge variant={MIRROR_TONE[s]}>{s === "unknown" ? row.original.status : t(`fed.state.${s}` as MessageKey)}</StatusBadge>;
      },
    },
    { id: "lag", accessorFn: (r) => r.lagMs ?? -1, header: t("fed.status.col.lag"), cell: ({ row }) => formatLag(row.original.lagMs, locale) },
    {
      id: "last",
      accessorFn: (r) => r.lastEventTime ?? "",
      header: t("fed.status.col.lastEvent"),
      cell: ({ row }) => formatDate(row.original.lastEventTime, locale),
    },
    { id: "inProgress", accessorFn: (r) => r.binaryTasksInProgress ?? 0, header: t("fed.status.col.inProgress") },
    { id: "failed", accessorFn: (r) => r.binaryTasksFailed ?? 0, header: t("fed.status.col.failed") },
  ];

  let body;
  if (!routed) body = <NotServed />;
  else if (status.isPending) body = <Loading />;
  else if (status.isError) body = <ErrorState error={status.error} onRetry={() => void status.refetch()} />;
  else {
    const s = status.data;
    body = (
      <div className="flex flex-col gap-4">
        <KpiStrip
          dense
          metrics={[
            { id: "full", label: t("fed.status.fullyReplicated"), value: n(s.fullyReplicatedCount) },
            { id: "meta", label: t("fed.status.metadataOnly"), value: n(s.metadataOnlyCount), subtitle: t("fed.status.metadataOnly.hint") },
            { id: "progress", label: t("fed.status.inProgress"), value: n(s.binaryTasksInProgress) },
            { id: "failed", label: t("fed.status.failed"), value: n(s.binaryTasksFailed) },
          ]}
        />
        <section aria-label={t("fed.status.mirrors")}>
          <DataTable columns={columns} data={s.mirrors ?? []} getRowId={(r) => r.url} emptyLabel={t("fed.status.noMirrors")} density="compact" />
        </section>
      </div>
    );
  }

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle>{t("fed.status.title", { key: repoKey })}</DialogTitle>
          <DialogDescription>{t("fed.status.description")}</DialogDescription>
        </DialogHeader>
        {body}
        <p role="status" className="text-sm text-muted-foreground empty:hidden">
          {sync.isPending ? t("fed.status.syncing") : done}
        </p>
        {sync.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{message(sync.error)}</AlertDescription>
          </Alert>
        ) : null}
        <DialogFooter>
          <Button type="button" variant="outline" disabled={sync.isPending} onClick={() => setConfirmForce(true)}>
            {t("fed.status.forceSync")}
          </Button>
          <Button type="button" disabled={sync.isPending} onClick={() => sync.mutate(false)}>
            <RefreshCw aria-hidden="true" />
            {t("fed.status.fullSync")}
          </Button>
        </DialogFooter>
      </DialogContent>
      <AlertDialog open={confirmForce} onOpenChange={setConfirmForce}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("fed.status.forceSync.title", { key: repoKey })}</AlertDialogTitle>
            <AlertDialogDescription>{t("fed.status.forceSync.description")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction onClick={() => sync.mutate(true)}>{t("fed.status.forceSync")}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Dialog>
  );
}
