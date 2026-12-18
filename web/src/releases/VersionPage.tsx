/**
 * `/release-bundles/:name/:version` (task 8.3): one release bundle version.
 * A sidebar with the version's details and an editable tag; tabs (in
 * `?tab=`) Timeline (default), Content, Content graph, Spec, Properties and
 * Evidence (task 8.7). Admins get Actions › Promote (task 8.4), Rollback
 * version and Delete version. A version received from another site shows its local timeline,
 * content, evidence and properties.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, ChevronDown, Pencil } from "lucide-react";
import { useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import { MetadataPanel, TagChip, type MetadataField } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@indentia/ui/primitives/dropdown-menu";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { ApiError, queries } from "../api";
import type { ReleaseBundleVersion } from "../api/types";
import { useProjectScope, withScope } from "../app/scope";
import { None } from "../builds/BuildsPage";
import { ErrorState, Loading } from "../components/State";
import { EVIDENCE_PARAM, EvidenceTab, SUBJECT_PARAM } from "../evidence/EvidenceTab";
import { bundleContentEvidence, entityEvidence } from "../evidence/queries";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { bundlePath, statusVariant } from "./model";
import { bundleKeys, bundleVersion, lifecycleOf, versionSignature, versionStatus } from "./queries";
import { ExportDialog, exportServed } from "./ExportDialog";
import type { DeletedExport } from "./exportModel";
import { PromoteDialog } from "./PromoteDialog";
import { canPromote, lifecycleStages } from "./stagesModel";
import { useStatusLabel } from "./ReleaseBundlesPage";
import { DeleteVersionDialog, RollbackDialog, TagForm, type VersionRef } from "./VersionDialogs";
import { ContentTab, GraphTab, SpecTab, TimelineTab, VersionPropertiesTab } from "./VersionTabs";
import { isReceived, tabsOf, versionTab, type VersionTab } from "./versionModel";

/** Router state the bundle page reads after a version was deleted. */
export type DeletedState = { deletedVersion?: string };

const BUSY = new Set(["PROCESSING", "STARTED", "DELETING"]);

export function VersionRoute() {
  const { name = "", version = "" } = useParams();
  return <VersionPage key={`${name}/${version}`} name={name} version={version} />;
}

function VersionPage({ name, version }: { name: string; version: string }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const client = useQueryClient();
  const [project] = useProjectScope();
  const [params, setParams] = useSearchParams();
  const me = useQuery(queries.me());
  const isAdmin = !!me.data?.is_admin;
  const record = useQuery(bundleVersion(name, version, project));
  const status = useQuery({
    ...versionStatus(name, version, project),
    // While the version is being created, follow its status.
    refetchInterval: (q) => (BUSY.has((q.state.data?.status ?? "").toUpperCase()) ? 3000 : false),
  });
  const lifecycle = useQuery({ ...lifecycleOf(project), enabled: isAdmin });
  const [dialog, setDialog] = useState<"delete" | "rollback" | "promote" | "export" | null>(null);
  // An archive deleted from the Export window stays on the timeline (task 8.5).
  const [deletedExport, setDeletedExport] = useState<DeletedExport>();
  const [notice, setNotice] = useState("");
  const target: VersionRef = { name, version, project };

  const back = (
    <Link
      to={withScope(bundlePath(name), project)}
      className="inline-flex w-fit items-center gap-1 text-sm text-muted-foreground underline-offset-4 hover:underline"
    >
      <ArrowLeft aria-hidden="true" className="size-4" />
      {t("bundleVersion.back", { name })}
    </Link>
  );
  const title = t("bundleVersion.title", { name, version });

  if (record.isPending || record.isError) {
    const notFound = record.isError && record.error instanceof ApiError && record.error.status === 404;
    let body;
    if (record.isPending) body = <Loading />;
    else if (notFound) {
      body = (
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t("bundleVersion.notFound", { name, version })}</EmptyTitle>
            <EmptyDescription>{project ? t("bundleVersion.notFound.project", { project }) : t("bundleVersion.notFound.hint")}</EmptyDescription>
          </EmptyHeader>
          <EmptyContent>{back}</EmptyContent>
        </Empty>
      );
    } else body = <ErrorState error={record.error} onRetry={() => void record.refetch()} />;
    return (
      <section className="flex flex-col gap-4">
        {back}
        <PageHeading title={title} />
        {body}
      </section>
    );
  }

  const data = record.data;
  const received = isReceived(data);
  const current = status.data?.status ?? data.status;
  const processing = BUSY.has((current ?? "").toUpperCase());
  const failedMessages = (status.data?.messages ?? []).map((m) => m?.text || m?.message || "").filter(Boolean);
  // The evidence tab reads the bundle's own evidence: only on a server that routes it.
  const evidenceServed = served("GET /evidence/api/v1/entity/:p/:p");
  const shownTabs = tabsOf(received).filter((v) => v !== "evidence" || evidenceServed);
  const asked = versionTab(params.get("tab"), received);
  const tab = shownTabs.includes(asked) ? asked : "timeline";
  const setTab = (v: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (v === "timeline") p.delete("tab");
        else p.set("tab", v);
        if (v !== "evidence") {
          p.delete(EVIDENCE_PARAM);
          p.delete(SUBJECT_PARAM);
        }
        return p;
      },
      { replace: true },
    );
  /** Evidence tab with one record open (timeline) or filtered to one file (content graph). */
  const showEvidence = (key: typeof EVIDENCE_PARAM | typeof SUBJECT_PARAM, value: string) =>
    setParams((prev) => {
      const p = new URLSearchParams(prev);
      p.set("tab", "evidence");
      p.delete(EVIDENCE_PARAM);
      p.delete(SUBJECT_PARAM);
      p.set(key, value);
      return p;
    });
  const changed = (message: string) => {
    setDialog(null);
    setNotice(message);
    void client.invalidateQueries({ queryKey: bundleKeys.all });
  };

  const promotable = canPromote({ status: current });
  let promoteLabel = t("bundleVersion.promote.menu");
  if (!promotable) promoteLabel = t("bundleVersion.promote.notReady");
  else if (lifecycle.isPending) promoteLabel = t("bundleVersion.promote.loading");
  else if (lifecycle.isError) promoteLabel = t("bundleVersion.promote.error");
  const actions = isAdmin ? (
      <DropdownMenu modal={false}>
        <DropdownMenuTrigger asChild>
          <Button type="button" variant="outline">
            {t("bundleVersion.actions")}
            <ChevronDown aria-hidden="true" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuItem disabled={!promotable || !lifecycle.isSuccess} onSelect={() => setDialog("promote")}>
            {promoteLabel}
          </DropdownMenuItem>
          {/* Export: versions created here, on a server that does not refuse it (Enterprise Plus). */}
          {received || !exportServed() ? null : (
            <DropdownMenuItem disabled={!promotable} onSelect={() => setDialog("export")}>
              {promotable ? t("bundleExport.menu") : t("bundleExport.notReady")}
            </DropdownMenuItem>
          )}
          <DropdownMenuItem disabled={!data.current_stage} onSelect={() => setDialog("rollback")}>
            {data.current_stage ? t("bundleVersion.rollback.menu", { stage: data.current_stage }) : t("bundleVersion.rollback.none")}
          </DropdownMenuItem>
          {received ? null : (
            <DropdownMenuItem variant="destructive" onSelect={() => setDialog("delete")}>
              {t("bundleVersion.delete.menu")}
            </DropdownMenuItem>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
    ) : null;

  const panel = (v: VersionTab) => {
    switch (v) {
      case "timeline":
        return (
          <TimelineTab
            target={target}
            record={data}
            received={received}
            deletedExport={deletedExport}
            creationMessages={failedMessages}
            onEvidence={(id) => showEvidence(EVIDENCE_PARAM, id)}
          />
        );
      case "content":
        return <ContentTab target={target} record={data} received={received} processing={processing} />;
      case "graph":
        return <GraphTab target={target} record={data} processing={processing} onEvidence={(path) => showEvidence(SUBJECT_PARAM, path)} />;
      case "spec":
        return <SpecTab target={target} record={data} />;
      case "properties":
        return <VersionPropertiesTab target={target} record={data} readOnly={received} />;
      case "evidence":
        return (
          <EvidenceTab
            label={t("evidence.tab")}
            isAdmin={isAdmin}
            subjectFilter
            emptyHint={t("bundleVersion.evidence.empty.hint")}
            sources={[
              { query: entityEvidence("release-bundle", `${target.name}:${target.version}`, project), subject: `${target.name} ${target.version}`, origin: "bundle" },
              { query: bundleContentEvidence(target.name, target.version, project), subject: target.name, origin: "content", optional: true },
            ]}
          />
        );
    }
  };

  return (
    <section className="flex flex-col gap-4">
      {back}
      <PageHeading
        title={title}
        description={
          <span className="flex flex-wrap items-center gap-2">
            {received ? <Badge variant="secondary">{t("bundles.source.received")}</Badge> : null}
            {project ? <Badge variant="outline">{project}</Badge> : null}
          </span>
        }
        actions={actions}
      />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {notice}
      </p>
      {(current ?? "").toUpperCase() === "FAILED" ? (
        <Alert variant="destructive" role="alert">
          <AlertTitle>{t("bundleVersion.failed")}</AlertTitle>
          <AlertDescription>{failedMessages.length ? failedMessages.join(" ") : t("bundleVersion.failed.hint")}</AlertDescription>
        </Alert>
      ) : null}
      <div className="grid items-start gap-6 lg:grid-cols-[minmax(0,1fr)_20rem]">
        <Tabs value={tab} onValueChange={setTab} className="min-w-0 lg:order-1">
          <TabsList variant="line" aria-label={t("bundleVersion.tabs")} className="flex-wrap">
            {shownTabs.map((v) => (
              <TabsTrigger key={v} value={v}>
                {t(`bundleVersion.tab.${v}` as MessageKey)}
              </TabsTrigger>
            ))}
          </TabsList>
          {shownTabs.map((v) => (
            <TabsContent key={v} value={v} className="pt-4">
              {tab === v ? panel(v) : null}
            </TabsContent>
          ))}
        </Tabs>
        <Sidebar target={target} data={data} current={current} statusFailed={status.isError} onRetryStatus={() => void status.refetch()} editable={!received} onChanged={changed} />
      </div>
      {dialog === "promote" && lifecycle.isSuccess ? (
        <PromoteDialog
          target={target}
          current={data.current_stage}
          stages={lifecycleStages(lifecycle.data)}
          onClose={() => setDialog(null)}
          onPromoted={() => void client.invalidateQueries({ queryKey: bundleKeys.all })}
        />
      ) : null}
      {dialog === "export" ? (
        <ExportDialog
          target={target}
          onClose={() => setDialog(null)}
          onDeleted={(d) => {
            setDeletedExport(d);
            setNotice(t("bundleExport.deleted"));
          }}
        />
      ) : null}
      {dialog === "rollback" && data.current_stage ? <RollbackDialog target={target} stage={data.current_stage} onClose={() => setDialog(null)} onDone={changed} /> : null}
      {dialog === "delete" ? (
        <DeleteVersionDialog
          target={target}
          onClose={() => setDialog(null)}
          onDone={() => {
            void client.invalidateQueries({ queryKey: bundleKeys.all });
            navigate(withScope(bundlePath(name), project), { state: { deletedVersion: version } satisfies DeletedState });
          }}
        />
      ) : null}
    </section>
  );
}

/** Version details and the tag (pencil opens the inline editor). */
function Sidebar({
  target,
  data,
  current,
  statusFailed,
  onRetryStatus,
  editable,
  onChanged,
}: {
  target: VersionRef;
  data: ReleaseBundleVersion;
  current?: string;
  statusFailed: boolean;
  onRetryStatus: () => void;
  editable: boolean;
  onChanged: (message: string) => void;
}) {
  const { t, locale } = useI18n();
  const statusLabel = useStatusLabel();
  const signature = useQuery(versionSignature(target.name, target.version, target.project));
  const [editing, setEditing] = useState(false);

  let signed: MetadataField["value"];
  if (signature.isPending) signed = t("bundles.loadingCell");
  else if (signature.isError) {
    signed = (
      <span className="flex flex-wrap items-center gap-1">
        {t("bundles.unavailable")}
        <Button variant="link" size="sm" className="h-auto p-0" onClick={() => void signature.refetch()}>
          {t("common.retry")}
        </Button>
      </span>
    );
  } else if (signature.data?.key_name) {
    signed = [signature.data.key_name, signature.data.key_type, signature.data.verified === undefined ? undefined : signature.data.verified ? t("bundleVersion.signature.verified") : t("bundleVersion.signature.unverified")]
      .filter(Boolean)
      .join(" · ");
  } else signed = t("bundleVersion.signature.none");

  const fields: MetadataField[] = [
    {
      label: t("bundles.versions.col.status"),
      value: (
        <span className="flex flex-wrap items-center gap-1">
          {current ? (
            <StatusBadge variant={statusVariant(current)} textCase="normal">
              {statusLabel(current)}
            </StatusBadge>
          ) : (
            <None />
          )}
          {statusFailed ? (
            <Button variant="link" size="sm" className="h-auto p-0" onClick={onRetryStatus} aria-label={t("bundleVersion.status.retry")}>
              {t("common.retry")}
            </Button>
          ) : null}
        </span>
      ),
    },
    { label: t("bundles.versions.col.stage"), value: data.current_stage || t("bundles.stage.none") },
    { label: t("bundleVersion.created"), value: formatDate(data.created, locale) },
    { label: t("bundles.versions.col.createdBy"), value: data.created_by || "—" },
    { label: t("bundleVersion.origin"), value: isReceived(data) ? t("bundles.source.received") : t("bundles.source.created") },
    { label: t("bundleVersion.project"), value: data.project_key || target.project || t("bundleVersion.project.default") },
    { label: t("bundleVersion.repository"), value: data.repository_key || "—", copyable: !!data.repository_key },
    { label: t("bundleVersion.signature"), value: signed },
  ];
  const tagAction = editable && !editing ? (
    <Button type="button" variant="ghost" size="icon-xs" aria-label={t("bundleVersion.tag.edit")} title={t("bundleVersion.tag.edit")} onClick={() => setEditing(true)}>
      <Pencil aria-hidden="true" />
    </Button>
  ) : undefined;

  return (
    <aside aria-label={t("bundleVersion.details")} className="flex flex-col gap-3 lg:order-2">
      <MetadataPanel
        sections={[
          { id: "details", title: t("bundleVersion.details"), fields },
          { id: "tag", title: t("bundleVersion.tag"), action: tagAction, fields: [{ label: t("bundleVersion.tag"), value: data.tag ? <TagChip label={data.tag} /> : t("bundleVersion.tag.none") }] },
        ]}
      />
      {editing ? (
        <TagForm
          target={target}
          current={data.tag}
          onClose={() => setEditing(false)}
          onDone={(message) => {
            setEditing(false);
            onChanged(message);
          }}
        />
      ) : null}
    </aside>
  );
}
