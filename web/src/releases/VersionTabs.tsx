/**
 * Tabs of the release bundle version page (task 8.3): Timeline with an event
 * drawer, Content (releasables), Content graph, Spec and Properties.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Download, ExternalLink, Pencil, Plus, ShieldCheck, ShieldQuestion, Trash2 } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { Link } from "react-router";
import { CodeBlock } from "@indentia/ui/ops/agentic";
import { ActivityFeed, DataTable, DetailDrawer, MetadataPanel, TreeTable, type MetadataField, type TreeTableNode } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { SearchField } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import type { ReleaseBundleVersion } from "../api/types";
import { propertyRows, type PropertyRow } from "../artifacts/details/propertyModel";
import { withScope } from "../app/scope";
import { None } from "../builds/BuildsPage";
import { buildPath } from "../builds/model";
import { Nothing, saveFile } from "../builds/RunTabs";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { packageUrl } from "../packages/model";
import { formatDate } from "../packages/PackagesPage";
import { bundlePath, statusVariant } from "./model";
import { exportEvents, type DeletedExport } from "./exportModel";
import { bundleKeys, exportStatus, receivedArtifacts, versionPromotions } from "./queries";
import { exportServed } from "./ExportDialog";
import { PartError, useStatusLabel } from "./ReleaseBundlesPage";
import { BundlePropertyDialog, DeletePropertyDialog, type VersionRef } from "./VersionDialogs";
import {
  activityStatus,
  contentGraph,
  gatePassed,
  matchesReleasable,
  releasables,
  SPEC_MAX_LINES,
  specOf,
  timelineEvents,
  type ContentSource,
  type GraphNode,
  type Releasable,
  type TimelineEvent,
} from "./versionModel";

type TabProps = { target: VersionRef; record: ReleaseBundleVersion };

/** A link that opens in a new tab, saying so to screen readers. */
function NewTabLink({ to, children }: { to: string; children: ReactNode }) {
  const { t } = useI18n();
  return (
    <a href={to} target="_blank" rel="noreferrer noopener" className="inline-flex items-center gap-1 text-primary underline-offset-4 hover:underline">
      {children}
      <ExternalLink aria-hidden="true" className="size-3.5" />
      <span className="sr-only">{t("bundleVersion.newTab")}</span>
    </a>
  );
}

function useEventTitle() {
  const { t } = useI18n();
  return (e: TimelineEvent) => {
    if (e.kind === "created") return t("bundleVersion.event.created");
    if (e.kind === "exported") return e.archiveDeleted ? t("bundleVersion.event.exported.deleted") : t("bundleVersion.event.exported");
    if (e.kind === "exportDeleted") return t("bundleVersion.event.exportDeleted");
    if (e.kind === "rollback") return e.target ? t("bundleVersion.event.rollback", { from: e.source ?? "?", to: e.target }) : t("bundleVersion.event.rollback.none", { from: e.source ?? "?" });
    return t("bundleVersion.event.promotion", { stage: e.target ?? "?" });
  };
}

/** Timeline (default tab): creation, promotions and rollbacks newest first; an event opens its details in a drawer. */
export function TimelineTab({
  target,
  record,
  creationMessages,
  onEvidence,
  received = false,
  deletedExport,
}: TabProps & { creationMessages: string[]; onEvidence: (id: string) => void; received?: boolean; deletedExport?: DeletedExport }) {
  const { t, locale } = useI18n();
  const statusLabel = useStatusLabel();
  const title = useEventTitle();
  const promotions = useQuery(versionPromotions(target.name, target.version, target.project));
  // Exports (task 8.5) belong to versions created here.
  const exported = useQuery({ ...exportStatus(target.name, target.version, target.project), enabled: !received && exportServed() });
  const [selected, setSelected] = useState<string>();
  const drawerRef = useRef<HTMLDivElement>(null);
  const opener = useRef<HTMLElement | null>(null);

  // The drawer is not modal: focus moves into it when it opens and back to the event when it closes.
  useEffect(() => {
    if (selected) drawerRef.current?.querySelector<HTMLElement>("button")?.focus();
    else opener.current?.focus();
  }, [selected]);

  if (promotions.isPending) return <Loading />;
  const events = timelineEvents(record, promotions.data ?? [], creationMessages, received ? [] : exportEvents(exported.data, deletedExport));
  const event = events.find((e) => e.id === selected);
  const select = (id: string) => {
    opener.current = document.activeElement as HTMLElement | null;
    setSelected((cur) => (cur === id ? undefined : id));
  };

  const fields = (e: TimelineEvent): MetadataField[] => [
    { label: t("bundleVersion.event.time"), value: formatDate(e.time, locale) },
    { label: t("bundleVersion.event.by"), value: e.by || "—" },
    {
      label: t("bundleVersion.event.status"),
      value: e.status ? (
        <StatusBadge variant={statusVariant(e.status)} textCase="normal">
          {statusLabel(e.status)}
        </StatusBadge>
      ) : (
        "—"
      ),
    },
    ...(e.kind !== "promotion" && e.kind !== "rollback" ? [] : [{ label: t("bundleVersion.event.from"), value: e.source || t("bundles.stage.none") }, { label: t("bundleVersion.event.to"), value: e.target || t("bundles.stage.none") }]),
    ...(e.comment ? [{ label: t("bundleVersion.event.comment"), value: e.comment }] : []),
  ];

  return (
    <div className="flex flex-col gap-3">
      {promotions.isError ? <PartError text={t("bundleVersion.timeline.partial")} onRetry={() => void promotions.refetch()} /> : null}
      {exported.isError ? <PartError text={t("bundleVersion.timeline.exportError")} onRetry={() => void exported.refetch()} /> : null}
      <ActivityFeed
        title={t("bundleVersion.timeline.title")}
        items={events.map((e) => ({
          id: e.id,
          label: title(e),
          sublabel:
            e.kind === "exportDeleted"
              ? t("bundleVersion.event.exportDeleted.hint")
              : [e.by, e.status ? statusLabel(e.status) : t("bundleVersion.event.noStatus")].filter(Boolean).join(" · "),
          status: activityStatus(e.status),
          time: formatDate(e.time, locale),
        }))}
        selectedId={selected}
        onSelect={select}
      />
      <div ref={drawerRef} className="contents" onKeyDown={(k) => k.key === "Escape" && setSelected(undefined)}>
        <DetailDrawer open={!!event} onClose={() => setSelected(undefined)} title={event ? title(event) : ""}>
          {event ? (
            <div className="flex flex-col gap-4">
              <MetadataPanel sections={[{ id: "event", title: t("bundleVersion.event.details"), fields: fields(event) }]} />
              {event.evaluations.length ? (
                <section aria-labelledby="event-gates" className="flex flex-col gap-2">
                  <h3 id="event-gates" className="text-sm font-medium">
                    {t("bundleVersion.event.gates")}
                  </h3>
                  <ul className="flex flex-col gap-1 text-sm">
                    {event.evaluations.map((g) => (
                      <li key={g.name} className="flex flex-wrap items-center gap-2">
                        <StatusBadge variant={gatePassed(g) ? "success" : "critical"} textCase="normal">
                          {gatePassed(g) ? t("bundleVersion.event.gate.pass") : t("bundleVersion.event.gate.fail")}
                        </StatusBadge>
                        <span className="font-mono">{g.name}</span>
                        {g.message ? <span className="text-muted-foreground">{g.message}</span> : null}
                      </li>
                    ))}
                  </ul>
                </section>
              ) : null}
              {event.messages.length ? (
                <ul className="flex list-disc flex-col gap-1 pl-5 text-sm" aria-label={t("bundleVersion.event.messages")}>
                  {event.messages.map((m) => (
                    <li key={m}>{m}</li>
                  ))}
                </ul>
              ) : null}
              {event.evidenceId ? (
                <Button type="button" variant="outline" size="sm" className="self-start" onClick={() => onEvidence(event.evidenceId!)}>
                  {t("bundleVersion.event.evidence")}
                </Button>
              ) : null}
            </div>
          ) : null}
        </DetailDrawer>
      </div>
    </div>
  );
}

/** Files of the version: from the record, or from the received-files call for a received version. */
function useArtifacts(target: VersionRef, record: ReleaseBundleVersion, received: boolean) {
  const list = useQuery({ ...receivedArtifacts(target.name, target.version, target.project), enabled: received });
  return received ? list : { isPending: false, isError: false, error: null, data: record.artifacts ?? [], refetch: list.refetch };
}

function SourceCell({ source, project, newTab }: { source: ContentSource; project?: string; newTab?: boolean }) {
  const { t } = useI18n();
  if (source.kind === "direct") return <span className="text-muted-foreground">{t("bundleVersion.content.direct")}</span>;
  const to = withScope(source.kind === "build" ? buildPath(source.name, source.number) : bundlePath(source.name, source.version), project);
  const label = source.kind === "build" ? t("bundleVersion.content.build", { name: source.name, number: source.number }) : t("bundleVersion.content.bundle", { name: source.name, version: source.version });
  return newTab ? (
    <NewTabLink to={to}>{label}</NewTabLink>
  ) : (
    <Link to={to} className="underline-offset-4 hover:underline">
      {label}
    </Link>
  );
}

function EvidenceMark({ count, verified }: { count: number; verified: boolean }) {
  const { t } = useI18n();
  if (!count) return <None />;
  const label = verified ? t("bundleVersion.evidence.verified", { count }) : t("bundleVersion.evidence.unverified", { count });
  const Icon = verified ? ShieldCheck : ShieldQuestion;
  return (
    <span className="inline-flex items-center gap-1" title={label}>
      <Icon aria-hidden="true" className={verified ? "size-4 text-emerald-600 dark:text-emerald-400" : "size-4 text-muted-foreground"} />
      <span className="sr-only">{label}</span>
      <span aria-hidden="true" className="tabular-nums">
        {count}
      </span>
    </span>
  );
}

function ContentState({ list, processing, children }: { list: ReturnType<typeof useArtifacts>; processing: boolean; children: (items: Releasable[]) => ReactNode }) {
  const { t } = useI18n();
  if (list.isPending) return <Loading />;
  if (list.isError) return <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  const items = releasables(list.data ?? []);
  if (items.length === 0) {
    return processing ? (
      <Nothing title={t("bundleVersion.content.processing")} hint={t("bundleVersion.content.processing.hint")} />
    ) : (
      <Nothing title={t("bundleVersion.content.empty")} hint={t("bundleVersion.content.empty.hint")} />
    );
  }
  return <>{children(items)}</>;
}

/** Content: the releasables with name and version, the build or bundle they came from and whether they carry evidence. */
export function ContentTab({ target, record, received, processing }: TabProps & { received: boolean; processing: boolean }) {
  const { t } = useI18n();
  const list = useArtifacts(target, record, received);
  const [q, setQ] = useState("");
  const columns: ColumnDef<Releasable, unknown>[] = [
    {
      id: "name",
      accessorKey: "name",
      header: t("bundleVersion.content.col.name"),
      cell: ({ row }) => (
        <span className="flex flex-wrap items-center gap-2">
          {row.original.type && row.original.version ? (
            <Link
              className="font-medium underline-offset-4 hover:underline"
              to={withScope(`${packageUrl(row.original.type, row.original.name)}/${encodeURIComponent(row.original.version)}`, target.project)}
            >
              {row.original.name}
            </Link>
          ) : (
            <span className="font-medium break-all">{row.original.name}</span>
          )}
          {row.original.type ? <Badge variant="outline">{row.original.type}</Badge> : null}
        </span>
      ),
    },
    { id: "version", accessorFn: (r) => r.version ?? "", header: t("bundleVersion.content.col.version"), cell: ({ row }) => row.original.version || <None /> },
    {
      id: "source",
      accessorFn: (r) => (r.source.kind === "direct" ? "" : r.source.name),
      header: t("bundleVersion.content.col.source"),
      cell: ({ row }) => <SourceCell source={row.original.source} project={target.project} />,
    },
    { id: "files", accessorFn: (r) => r.files.length, header: t("bundleVersion.content.col.files"), cell: ({ row }) => <span className="tabular-nums">{row.original.files.length}</span> },
    {
      id: "evidence",
      accessorFn: (r) => r.evidence,
      header: t("bundleVersion.content.col.evidence"),
      cell: ({ row }) => <EvidenceMark count={row.original.evidence} verified={row.original.verified} />,
    },
  ];
  return (
    <ContentState list={list} processing={processing}>
      {(items) => {
        const shown = items.filter((r) => matchesReleasable(r, q));
        return (
          <div className="flex flex-col gap-3">
            <div className="flex flex-wrap items-end gap-3">
              <SearchField
                id="version-content-q"
                label={t("bundleVersion.content.search")}
                placeholder={t("bundleVersion.content.search.placeholder")}
                value={q}
                onChange={(e) => setQ(e.target.value)}
                className="min-w-64 flex-1"
              />
              <span className="text-xs text-muted-foreground" aria-live="polite">
                {t("bundleVersion.content.shown", { shown: shown.length, total: items.length })}
              </span>
            </div>
            <DataTable columns={columns} data={shown} getRowId={(r) => r.id} maxHeight="60vh" emptyLabel={t("bundleVersion.content.noMatch")} />
          </div>
        );
      }}
    </ContentState>
  );
}

/** Content graph: bundle → builds and bundles → packages → evidence, as an expandable tree (see UI-GAPS 8.3). */
export function GraphTab({ target, record, processing, onEvidence }: TabProps & { processing: boolean; onEvidence: (subject: string) => void }) {
  const { t } = useI18n();
  const list = useArtifacts(target, record, false);
  const kind = (n: GraphNode) => t(`bundleVersion.graph.kind.${n.kind}` as MessageKey);
  const toTree = (n: GraphNode): TreeTableNode => {
    let label: ReactNode = n.label;
    if (n.kind === "build" || n.kind === "source-bundle") label = <SourceCell source={n.source!} project={target.project} newTab />;
    else if (n.kind === "direct") label = t("bundleVersion.content.direct");
    else if (n.kind === "evidence")
      label = n.subject ? (
        <Button type="button" variant="link" size="sm" className="h-auto p-0" aria-label={t("evidence.graph.view", { name: n.owner ?? "" })} onClick={() => onEvidence(n.subject!)}>
          <EvidenceMark count={n.evidence ?? 0} verified={!!n.verified} />
        </Button>
      ) : (
        <EvidenceMark count={n.evidence ?? 0} verified={!!n.verified} />
      );
    return {
      id: n.id,
      cells: [label, kind(n)],
      status: n.kind === "evidence" ? { label: n.verified ? t("bundleVersion.graph.verified") : t("bundleVersion.graph.unverified"), tone: n.verified ? "teal" : "amber" } : undefined,
      children: n.children.map(toTree),
    };
  };
  return (
    <ContentState list={list} processing={processing}>
      {(items) => {
        const root = contentGraph(target.name, target.version, items);
        const ids: string[] = [];
        const walk = (n: GraphNode) => {
          if (n.kind !== "package") ids.push(n.id);
          n.children.forEach(walk);
        };
        walk(root);
        return (
          <div className="flex flex-col gap-2">
            <p className="text-sm text-muted-foreground">{t("bundleVersion.graph.hint")}</p>
            <TreeTable
              columns={[
                { id: "node", label: t("bundleVersion.graph.col.node") },
                { id: "kind", label: t("bundleVersion.graph.col.kind"), width: "10rem" },
              ]}
              statusHeader={t("bundleVersion.graph.col.verified")}
              nodes={[toTree(root)]}
              defaultExpandedIds={ids}
            />
          </div>
        );
      }}
    </ContentState>
  );
}

/** Spec: the JSON of the creation request; too long to show is offered as a download only. */
export function SpecTab({ target, record }: TabProps) {
  const { t } = useI18n();
  const text = JSON.stringify(specOf(record), null, 2);
  const lines = text.split("\n").length;
  const download = (
    <Button type="button" variant="outline" size="sm" onClick={() => saveFile(new Blob([text], { type: "application/json" }), `${target.name}-${target.version}-spec.json`)}>
      <Download aria-hidden="true" />
      {t("bundleVersion.spec.download")}
    </Button>
  );
  if (lines > SPEC_MAX_LINES) {
    return (
      <div className="flex flex-col items-start gap-3">
        <Nothing title={t("bundleVersion.spec.tooLarge", { lines })} hint={t("bundleVersion.spec.tooLarge.hint", { max: SPEC_MAX_LINES })} />
        {download}
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center justify-between gap-2">
        <p className="text-sm text-muted-foreground">{t("bundleVersion.spec.hint")}</p>
        {download}
      </div>
      <CodeBlock code={text} language="JSON" className="max-h-[60vh] overflow-auto" />
    </div>
  );
}

type PropOpen = { kind: "add" } | { kind: "edit"; row: PropertyRow } | { kind: "delete"; row: PropertyRow } | null;

/** Properties: custom key/values of the version; add, edit and delete unless `readOnly` (received versions). */
export function VersionPropertiesTab({ target, record, readOnly }: TabProps & { readOnly: boolean }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [open, setOpen] = useState<PropOpen>(null);
  const [status, setStatus] = useState("");
  const rows = propertyRows(record.properties ?? {});
  const done = (message: string) => {
    setOpen(null);
    setStatus(message);
    void client.invalidateQueries({ queryKey: bundleKeys.all });
  };
  const columns: ColumnDef<PropertyRow, unknown>[] = [
    { accessorKey: "key", header: t("bundleVersion.props.name"), cell: ({ row }) => <span className="font-mono">{row.original.key}</span> },
    {
      id: "values",
      header: t("bundleVersion.props.values"),
      enableSorting: false,
      cell: ({ row }) => (
        <span className="flex flex-wrap gap-1">
          {row.original.values.map((v) => (
            <Badge key={v} variant="outline" className="font-mono">
              {v}
            </Badge>
          ))}
        </span>
      ),
    },
  ];
  if (!readOnly) {
    columns.push({
      id: "actions",
      header: () => <span className="sr-only">{t("bundleVersion.props.actions")}</span>,
      enableSorting: false,
      cell: ({ row }) => (
        <span className="flex justify-end gap-1">
          {(
            [
              ["edit", Pencil, "bundleVersion.props.edit"],
              ["delete", Trash2, "bundleVersion.props.deleteOne"],
            ] as const
          ).map(([kind, Icon, label]) => (
            <Button
              key={kind}
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={t(label, { name: row.original.key })}
              title={t(label, { name: row.original.key })}
              onClick={() => setOpen({ kind, row: row.original })}
            >
              <Icon aria-hidden="true" />
            </Button>
          ))}
        </span>
      ),
    });
  }
  return (
    <section aria-label={t("bundleVersion.tab.properties")} className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-2">
        <p className="text-xs text-muted-foreground">{readOnly ? t("bundleVersion.props.readOnly") : t("bundleVersion.props.hint")}</p>
        {readOnly ? null : (
          <Button type="button" size="sm" onClick={() => setOpen({ kind: "add" })}>
            <Plus aria-hidden="true" />
            {t("bundleVersion.props.add")}
          </Button>
        )}
      </div>
      <p role="status" className="text-xs text-muted-foreground empty:hidden">
        {status}
      </p>
      {rows.length === 0 ? (
        <Nothing title={t("bundleVersion.props.empty")} hint={readOnly ? undefined : t("bundleVersion.props.empty.hint")} />
      ) : (
        <DataTable columns={columns} data={rows} getRowId={(r) => r.key} emptyLabel={t("bundleVersion.props.empty")} />
      )}
      {open?.kind === "add" ? <BundlePropertyDialog target={target} taken={rows.map((r) => r.key)} onClose={() => setOpen(null)} onDone={done} /> : null}
      {open?.kind === "edit" ? <BundlePropertyDialog key={open.row.key} target={target} edit={open.row} taken={[]} onClose={() => setOpen(null)} onDone={done} /> : null}
      {open?.kind === "delete" ? <DeletePropertyDialog target={target} row={open.row} onClose={() => setOpen(null)} onDone={done} /> : null}
    </section>
  );
}

