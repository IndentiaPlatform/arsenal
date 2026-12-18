/**
 * `/admin/webhooks` (task 9.2): webhooks of the header scope (all, with a
 * Project column, or one project's own) and the Troubleshooting tab
 * (`?tab=troubleshooting`). New webhook and Edit open the editor page; Delete
 * asks first and shows a refusal in the dialog.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Pencil, Plus, Trash2 } from "lucide-react";
import { useMemo, useState, type ReactNode } from "react";
import { Link, useLocation, useSearchParams } from "react-router";
import { DataTable, TagChip } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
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
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { webhooks } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { message, StatusLine } from "../settings/shared";
import { eventLabel, webhookRows, type WebhookRow } from "./model";
import { webhookKeys, webhookList } from "./queries";
import { Troubleshooting } from "./Troubleshooting";

type Tab = "webhooks" | "troubleshooting";

export function WebhooksPage() {
  const { t } = useI18n();
  const [project] = useProjectScope();
  const [params, setParams] = useSearchParams();
  // The delivery log tab, only on a server that routes it.
  const canTroubleshoot = served("GET /event/api/v1/troubleshooting");
  const tab: Tab = canTroubleshoot && params.get("tab") === "troubleshooting" ? "troubleshooting" : "webhooks";
  const location = useLocation();
  const [status, setStatus] = useState(() => (location.state as { done?: string } | null)?.done ?? "");

  const setTab = (next: Tab) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        p.delete("webhook");
        if (next === "webhooks") p.delete("tab");
        else p.set("tab", next);
        return p;
      },
      { replace: true },
    );

  const newButton = (
    <Button asChild>
      <Link to={withScope("/admin/webhooks/new", project)}>
        <Plus aria-hidden="true" />
        {t("webhooks.new")}
      </Link>
    </Button>
  );

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("webhooks.title")}
        description={project ? t("webhooks.description.project", { project }) : t("webhooks.description.global")}
        actions={newButton}
      />
      <StatusLine text={status} />
      <Tabs value={tab} onValueChange={(v) => setTab(v as Tab)}>
        <TabsList variant="line" aria-label={t("webhooks.tabs")}>
          <TabsTrigger value="webhooks">{t("webhooks.tab.list")}</TabsTrigger>
          {canTroubleshoot ? <TabsTrigger value="troubleshooting">{t("webhooks.tab.troubleshooting")}</TabsTrigger> : null}
        </TabsList>
        <TabsContent value="webhooks" className="pt-4">
          <WebhookList project={project} newButton={newButton} onStatus={setStatus} />
        </TabsContent>
        {canTroubleshoot ? (
          <TabsContent value="troubleshooting" className="pt-4">
            <Troubleshooting project={project} />
          </TabsContent>
        ) : null}
      </Tabs>
    </section>
  );
}

function WebhookList({ project, newButton, onStatus }: { project?: string; newButton: ReactNode; onStatus: (s: string) => void }) {
  const { t } = useI18n();
  const list = useQuery(webhookList());
  const rows = useMemo(() => webhookRows(list.data ?? [], project), [list.data, project]);
  const [deleting, setDeleting] = useState<string>();

  const columns = useMemo<ColumnDef<WebhookRow, unknown>[]>(() => {
    const cols: ColumnDef<WebhookRow, unknown>[] = [
      {
        id: "key",
        accessorKey: "key",
        header: t("webhooks.col.name"),
        cell: ({ row }) => (
          <span className="flex flex-col">
            <Link className="font-medium underline-offset-4 hover:underline" to={withScope(`/admin/webhooks/${encodeURIComponent(row.original.key)}`, project)}>
              {row.original.key}
            </Link>
            {row.original.description ? <span className="text-xs text-muted-foreground">{row.original.description}</span> : null}
          </span>
        ),
      },
    ];
    if (!project)
      cols.push({
        id: "project",
        accessorFn: (r) => r.project ?? "",
        header: t("webhooks.col.project"),
        cell: ({ row }) => row.original.project ?? <span className="text-muted-foreground">{t("webhooks.global")}</span>,
      });
    cols.push(
      {
        id: "kind",
        accessorKey: "kind",
        header: t("webhooks.col.kind"),
        cell: ({ row }) => <Badge variant="outline">{t(`webhooks.kind.${row.original.kind}`)}</Badge>,
      },
      {
        id: "events",
        enableSorting: false,
        header: t("webhooks.col.events"),
        cell: ({ row }) => (
          <span className="flex flex-col gap-1">
            <span className="text-xs text-muted-foreground">{domainName(t, row.original.domain)}</span>
            <span className="flex flex-wrap gap-1">
              {row.original.events.map((e) => (
                <TagChip key={e} label={eventLabel(e)} />
              ))}
            </span>
          </span>
        ),
      },
      { id: "url", accessorKey: "url", header: t("webhooks.col.url"), cell: ({ row }) => <span className="break-all font-mono text-xs">{row.original.url}</span> },
      {
        id: "status",
        accessorFn: (r) => (r.enabled ? 1 : 0),
        header: t("webhooks.col.status"),
        cell: ({ row }) => (
          <StatusBadge variant={row.original.enabled ? "success" : "neutral"} textCase="normal">
            {t(row.original.enabled ? "webhooks.enabled" : "webhooks.disabled")}
          </StatusBadge>
        ),
      },
      {
        id: "actions",
        enableSorting: false,
        header: () => <span className="sr-only">{t("users.col.actions")}</span>,
        cell: ({ row }) => (
          <div className="flex justify-end gap-1">
            <Button asChild variant="ghost" size="icon">
              <Link to={withScope(`/admin/webhooks/${encodeURIComponent(row.original.key)}`, project)} aria-label={t("webhooks.edit", { name: row.original.key })}>
                <Pencil aria-hidden="true" />
              </Link>
            </Button>
            <Button type="button" variant="ghost" size="icon" aria-label={t("webhooks.delete", { name: row.original.key })} onClick={() => setDeleting(row.original.key)}>
              <Trash2 aria-hidden="true" />
            </Button>
          </div>
        ),
      },
    );
    return cols;
  }, [t, project]);

  if (list.isPending) return <Loading />;
  if (list.isError) return <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  return (
    <section aria-label={t("webhooks.tab.list")} className="flex flex-col gap-2">
      {rows.length === 0 ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{project ? t("webhooks.empty.project", { project }) : t("webhooks.empty")}</EmptyTitle>
            <EmptyDescription>{t("webhooks.empty.hint")}</EmptyDescription>
          </EmptyHeader>
          <EmptyContent>{newButton}</EmptyContent>
        </Empty>
      ) : (
        <>
          <span className="text-xs text-muted-foreground" aria-live="polite">
            {t("webhooks.count", { total: rows.length })}
          </span>
          <DataTable columns={columns} data={rows} getRowId={(r) => r.key} maxHeight="60vh" emptyLabel={t("webhooks.empty")} />
        </>
      )}
      {deleting ? (
        <DeleteWebhookDialog
          name={deleting}
          onClose={() => setDeleting(undefined)}
          onDeleted={() => {
            onStatus(t("webhooks.deleted", { name: deleting }));
            setDeleting(undefined);
          }}
        />
      ) : null}
    </section>
  );
}

export const domainName = (t: (k: MessageKey) => string, domain: string) =>
  domain ? t(`webhooks.domain.${domain}` as MessageKey) || domain : "";

function DeleteWebhookDialog({ name, onClose, onDeleted }: { name: string; onClose: () => void; onDeleted: () => void }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const remove = useMutation({
    mutationFn: () => webhooks.remove(name),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: webhookKeys.all });
      onDeleted();
    },
  });
  return (
    <AlertDialog open onOpenChange={(o) => !o && onClose()}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("webhooks.delete.title", { name })}</AlertDialogTitle>
          <AlertDialogDescription>{t("webhooks.delete.description")}</AlertDialogDescription>
        </AlertDialogHeader>
        {remove.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{message(remove.error)}</AlertDescription>
          </Alert>
        ) : null}
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            disabled={remove.isPending}
            onClick={(e) => {
              // Keep the dialog open until the server answers, so a refusal can be shown in it.
              e.preventDefault();
              remove.mutate();
            }}
          >
            {t("webhooks.delete.confirm")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
