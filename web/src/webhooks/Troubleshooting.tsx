/**
 * Troubleshooting tab of `/admin/webhooks` (task 9.2): the last delivery of
 * each webhook; **All events** drills into one webhook (`?webhook=`), filtered
 * by status (`?status=`). **View** opens a drawer with the Request, Response,
 * Event and Error of a delivery.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { ArrowLeft, Eye, List } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router";
import { DataTable, DetailDrawer } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import type { WebhookMessage } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { deliveryRows, eventLabel, headerPairs, lastPerWebhook, prettyBody, statusVariant, type DeliveryRow, type DeliveryStatus } from "./model";
import { webhookLog } from "./queries";

const STATUSES = ["success", "failure"] as const;

export function Troubleshooting({ project }: { project?: string }) {
  const { t, locale } = useI18n();
  const [params, setParams] = useSearchParams();
  const webhook = params.get("webhook") || undefined;
  const statusFilter = (STATUSES as readonly string[]).includes(params.get("status") ?? "") ? (params.get("status") as DeliveryStatus) : undefined;
  const log = useQuery(webhookLog(webhook));
  const all = useMemo(() => deliveryRows(log.data ?? [], project), [log.data, project]);
  const rows = useMemo(() => (webhook ? all.filter((r) => !statusFilter || r.status === statusFilter) : lastPerWebhook(all)), [all, webhook, statusFilter]);
  const [open, setOpen] = useState<DeliveryRow>();

  // The drawer is not modal (UI-GAPS 3.6): focus moves into it when it opens, Escape closes it and focus returns to the row's View button.
  const drawerRef = useRef<HTMLDivElement>(null);
  const openerId = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (open) drawerRef.current?.querySelector<HTMLElement>("button")?.focus();
    else if (openerId.current) document.querySelector<HTMLElement>(`[data-delivery="${CSS.escape(openerId.current)}"]`)?.focus();
  }, [open]);

  const setParam = (patch: Record<string, string | undefined>) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        for (const [k, v] of Object.entries(patch)) {
          if (v) p.set(k, v);
          else p.delete(k);
        }
        return p;
      },
      { replace: true },
    );

  const when = (r: DeliveryRow) => (r.time ? new Date(r.time).toLocaleString(locale) : "—");

  const columns = useMemo<ColumnDef<DeliveryRow, unknown>[]>(() => {
    const cols: ColumnDef<DeliveryRow, unknown>[] = [];
    if (!webhook) cols.push({ id: "key", accessorKey: "key", header: t("webhooks.col.name"), cell: ({ row }) => <span className="font-medium">{row.original.key}</span> });
    if (!project && !webhook)
      cols.push({
        id: "project",
        accessorFn: (r) => r.project_key ?? "",
        header: t("webhooks.col.project"),
        cell: ({ row }) => row.original.project_key ?? <span className="text-muted-foreground">{t("webhooks.global")}</span>,
      });
    cols.push(
      { id: "time", accessorKey: "time", header: t(webhook ? "webhooks.log.col.time" : "webhooks.log.col.last"), cell: ({ row }) => when(row.original) },
      { id: "event", accessorFn: (r) => r.event_type ?? "", header: t("webhooks.log.col.event"), cell: ({ row }) => eventLabel(row.original.event_type ?? "—") },
      {
        id: "status",
        accessorKey: "status",
        header: t("webhooks.col.status"),
        cell: ({ row }) => (
          <StatusBadge variant={statusVariant(row.original.status)} textCase="normal">
            {t(`webhooks.log.status.${row.original.status}`)}
          </StatusBadge>
        ),
      },
      { id: "code", accessorFn: (r) => r.response?.status_code ?? 0, header: t("webhooks.log.col.code"), cell: ({ row }) => row.original.response?.status_code ?? "—" },
      {
        id: "actions",
        enableSorting: false,
        header: () => <span className="sr-only">{t("users.col.actions")}</span>,
        cell: ({ row }) => (
          <div className="flex justify-end gap-1">
            {!webhook ? (
              <Button type="button" variant="ghost" size="sm" onClick={() => setParam({ webhook: row.original.key, status: undefined })}>
                <List aria-hidden="true" />
                <span>{t("webhooks.log.all")}</span>
                {" "}
                <span className="sr-only">{t("webhooks.log.of", { name: row.original.key })}</span>
              </Button>
            ) : null}
            <Button
              type="button"
              variant="ghost"
              size="icon"
              data-delivery={row.original.rowId}
              aria-label={t("webhooks.log.view", { event: eventLabel(row.original.event_type ?? ""), time: when(row.original) })}
              onClick={() => {
                openerId.current = row.original.rowId;
                setOpen(row.original);
              }}
            >
              <Eye aria-hidden="true" />
            </Button>
          </div>
        ),
      },
    );
    return cols;
    // `when` and `setParam` only read the locale and the URL setter.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [t, locale, project, webhook]);

  let body;
  if (log.isPending) body = <Loading />;
  else if (log.isError) body = <ErrorState error={log.error} onRetry={() => void log.refetch()} />;
  else if (rows.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{statusFilter ? t("webhooks.log.noMatch") : t("webhooks.log.empty")}</EmptyTitle>
          <EmptyDescription>{t("webhooks.log.empty.hint")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  else body = <DataTable columns={columns} data={rows} getRowId={(r) => r.rowId} maxHeight="60vh" emptyLabel={t("webhooks.log.empty")} />;

  return (
    <section aria-label={t("webhooks.tab.troubleshooting")} className="flex flex-col gap-3">
      {webhook ? (
        <div className="flex flex-wrap items-end justify-between gap-3">
          <div className="flex flex-col gap-1">
            <Button type="button" variant="ghost" size="sm" className="w-fit" onClick={() => setParam({ webhook: undefined, status: undefined })}>
              <ArrowLeft aria-hidden="true" />
              {t("webhooks.log.back")}
            </Button>
            <h2 className="text-lg font-semibold">{t("webhooks.log.eventsOf", { name: webhook })}</h2>
          </div>
          <Field className="w-48">
            <FieldLabel htmlFor="webhook-log-status">{t("webhooks.log.filter")}</FieldLabel>
            <NativeSelect id="webhook-log-status" value={statusFilter ?? ""} onChange={(e) => setParam({ status: e.target.value || undefined })}>
              <NativeSelectOption value="">{t("webhooks.log.filter.all")}</NativeSelectOption>
              {STATUSES.map((s) => (
                <NativeSelectOption key={s} value={s}>
                  {t(`webhooks.log.status.${s}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Field>
        </div>
      ) : (
        <p className="text-sm text-muted-foreground">{t("webhooks.log.hint")}</p>
      )}
      {body}
      <div ref={drawerRef} className="contents" onKeyDown={(e) => e.key === "Escape" && setOpen(undefined)}>
        <DetailDrawer
          open={open !== undefined}
          onClose={() => setOpen(undefined)}
          title={open ? t("webhooks.log.drawer", { name: open.key, event: eventLabel(open.event_type ?? "") }) : ""}
          chips={open ? [{ label: t(`webhooks.log.status.${open.status}`), tone: open.status === "failure" ? "red" : open.status === "success" ? "teal" : "slate" }] : undefined}
          width={520}
          tabs={
            open
              ? [
                  { id: "request", label: t("webhooks.log.request"), content: <MessageView message={open.request} kind="request" /> },
                  { id: "response", label: t("webhooks.log.response"), content: <MessageView message={open.response} kind="response" /> },
                  { id: "event", label: t("webhooks.log.event"), content: <Pre label={t("webhooks.log.eventBody")} text={prettyBody(open.event)} empty={t("webhooks.log.none")} /> },
                  {
                    id: "error",
                    label: t("webhooks.log.error"),
                    content: open.error ? <p className="text-sm text-destructive">{open.error}</p> : <p className="text-sm text-muted-foreground">{t("webhooks.log.noError")}</p>,
                  },
                ]
              : undefined
          }
          defaultTab={open?.status === "failure" && open.error ? "error" : "request"}
        />
      </div>
    </section>
  );
}

function MessageView({ message, kind }: { message?: WebhookMessage; kind: "request" | "response" }) {
  const { t } = useI18n();
  if (!message) return <p className="text-sm text-muted-foreground">{t("webhooks.log.none")}</p>;
  const headers = headerPairs(message.headers);
  return (
    <div className="flex flex-col gap-3 text-sm">
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1">
        {kind === "request" ? (
          <>
            <dt className="text-muted-foreground">{t("webhooks.log.method")}</dt>
            <dd className="font-mono">{message.method ?? "—"}</dd>
            <dt className="text-muted-foreground">{t("webhooks.field.url")}</dt>
            <dd className="break-all font-mono">{message.url ?? "—"}</dd>
          </>
        ) : (
          <>
            <dt className="text-muted-foreground">{t("webhooks.log.col.code")}</dt>
            <dd className="font-mono">{message.status_code ?? "—"}</dd>
          </>
        )}
      </dl>
      <h3 className="font-semibold">{t("webhooks.log.headers")}</h3>
      {headers.length ? (
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 font-mono text-xs">
          {headers.map((h) => (
            <div key={h.name} className="contents">
              <dt className="text-muted-foreground">{h.name}</dt>
              <dd className="break-all">{h.value}</dd>
            </div>
          ))}
        </dl>
      ) : (
        <p className="text-muted-foreground">{t("webhooks.log.none")}</p>
      )}
      <h3 className="font-semibold">{t("webhooks.log.body")}</h3>
      <Pre label={t(kind === "request" ? "webhooks.log.requestBody" : "webhooks.log.responseBody")} text={prettyBody(message.body)} empty={t("webhooks.log.none")} />
    </div>
  );
}

function Pre({ label, text, empty }: { label: string; text: string; empty: string }) {
  if (!text) return <p className="text-sm text-muted-foreground">{empty}</p>;
  return (
    <pre tabIndex={0} aria-label={label} className="max-h-80 overflow-auto rounded-md bg-muted p-2 font-mono text-xs whitespace-pre-wrap break-all">
      {text}
    </pre>
  );
}
