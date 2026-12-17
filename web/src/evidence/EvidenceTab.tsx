/**
 * The shared Evidence tab (task 8.7), used on artifacts, package versions,
 * build runs and release bundle versions: a table of the evidence attached to
 * the subject (verified, type with provider, subject, created, created by;
 * View, Download and, for admins, Delete) and a viewer drawer opened by
 * `?evidence=<id>` with the Predicate (rendered up to 3000 lines, larger ones
 * offered as a download), the Spec and the signature.
 */
import { useMutation, useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Download, Eye, Trash2 } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useSearchParams } from "react-router";
import { CodeBlock } from "@indentia/ui/ops/agentic";
import { DataTable, DetailDrawer, MetadataPanel, type MetadataField } from "@indentia/ui/ops/data";
import { DocumentPreview } from "@indentia/ui/ops/forms";
import { StatusBadge } from "@indentia/ui/ops/kpi";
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
import { evidence } from "../api/evidence";
import type { EvidenceDetail } from "../api/types";
import { Nothing, saveFile } from "../builds/RunTabs";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { bySubject, downloadBody, downloadName, evidenceRows, MAX_RENDERED_LINES, shortType, viewable, type EvidenceRow } from "./model";
import { evidenceById, type EvidenceListQuery } from "./queries";

/** One list call feeding the table. `optional`: its failure is shown as a notice, the rest still lists. */
export type EvidenceSource = {
  query: EvidenceListQuery;
  /** Subject shown for records that do not name one. */
  subject: string;
  origin?: EvidenceRow["origin"];
  optional?: boolean;
};

export const EVIDENCE_PARAM = "evidence";
export const SUBJECT_PARAM = "subject";

async function download(client: ReturnType<typeof useQueryClient>, id: string) {
  const detail = await client.fetchQuery(evidenceById(id));
  saveFile(new Blob([downloadBody(detail)], { type: "application/json" }), downloadName(detail));
}

export function EvidenceTab({
  label,
  sources,
  isAdmin,
  toolbar,
  emptyHint,
  subjectFilter = false,
}: {
  /** Accessible name of the section. */
  label: string;
  sources: EvidenceSource[];
  isAdmin: boolean;
  /** Filters above the table (e.g. the repository of a package version). */
  toolbar?: ReactNode;
  emptyHint?: string;
  /** Honour `?subject=` (the content graph links to one file's evidence). */
  subjectFilter?: boolean;
}) {
  const { t, locale } = useI18n();
  const client = useQueryClient();
  const [params, setParams] = useSearchParams();
  const results = useQueries({ queries: sources.map((s) => s.query) });
  const [removing, setRemoving] = useState<EvidenceRow | undefined>();
  const [notice, setNotice] = useState<string | undefined>();
  const [downloadError, setDownloadError] = useState<string | undefined>();

  const setParam = (key: string, value: string | undefined) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set(key, value);
        else p.delete(key);
        return p;
      },
      { replace: true },
    );
  const open = (id: string) => setParam(EVIDENCE_PARAM, id);
  const openId = params.get(EVIDENCE_PARAM) ?? undefined;
  const subject = subjectFilter ? params.get(SUBJECT_PARAM) : null;

  const remove = useMutation({
    mutationFn: (id: string) => evidence.remove(id),
    onSuccess: (_, id) => {
      setNotice(t("evidence.deleted", { type: removing?.type ?? id }));
      setRemoving(undefined);
      if (openId === id) setParam(EVIDENCE_PARAM, undefined);
      void client.invalidateQueries({ queryKey: ["evidence"] });
    },
  });

  const onDownload = (id: string) => {
    setDownloadError(undefined);
    download(client, id).catch((e: unknown) => setDownloadError(e instanceof Error ? e.message : String(e)));
  };

  const required = sources.map((s, i) => ({ s, r: results[i]! })).filter((x) => !x.s.optional);
  const failedRequired = required.filter((x) => x.r.isError);
  const failedOptional = sources.map((s, i) => ({ s, r: results[i]! })).filter((x) => x.s.optional && x.r.isError);

  const loaded = !required.some((x) => x.r.isPending || x.r.isError);
  const all = loaded ? evidenceRows(sources.map((s, i) => ({ records: results[i]!.data ?? [], subject: s.subject, origin: s.origin }))) : [];
  const rows = bySubject(all, subject);
  // A content graph link to one file's single evidence opens its predicate straight away.
  const single = subject && rows.length === 1 ? rows[0]!.id : undefined;
  useEffect(() => {
    if (single) open(single);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only when the filtered list narrows to one record
  }, [single]);

  let body: ReactNode;
  if (required.some((x) => x.r.isPending)) body = <Loading />;
  else if (failedRequired.length) body = <ErrorState error={failedRequired[0]!.r.error} onRetry={() => failedRequired.forEach((x) => void x.r.refetch())} />;
  else {
    const columns: ColumnDef<EvidenceRow>[] = [
      {
        id: "verified",
        accessorFn: (r) => (r.verified ? 1 : 0),
        header: t("evidence.col.verified"),
        cell: ({ row }) =>
          row.original.verified ? (
            <StatusBadge variant="success" textCase="normal">{t("evidence.verified")}</StatusBadge>
          ) : (
            <StatusBadge variant="warning" textCase="normal">{t("evidence.unverified")}</StatusBadge>
          ),
      },
      {
        id: "type",
        accessorFn: (r) => r.type,
        header: t("evidence.col.type"),
        cell: ({ row }) => (
          <span className="flex flex-wrap items-center gap-1.5" title={row.original.predicateType}>
            <span className="font-medium">{row.original.type || "—"}</span>
            {row.original.provider ? <Badge variant="outline">{row.original.provider}</Badge> : null}
          </span>
        ),
      },
      {
        id: "subject",
        accessorFn: (r) => r.subject,
        header: t("evidence.col.subject"),
        cell: ({ row }) => (
          <span className="flex flex-wrap items-center gap-1.5">
            <span className="break-all font-mono text-xs">{row.original.subject}</span>
            {row.original.origin === "bundle" ? <Badge variant="secondary">{t("evidence.origin.bundle")}</Badge> : null}
          </span>
        ),
      },
      { id: "created", accessorFn: (r) => r.created ?? "", header: t("evidence.col.created"), cell: ({ row }) => formatDate(row.original.created, locale) },
      { id: "createdBy", accessorFn: (r) => r.createdBy ?? "", header: t("evidence.col.createdBy"), cell: ({ row }) => row.original.createdBy || "—" },
      {
        id: "actions",
        enableSorting: false,
        header: () => <span className="sr-only">{t("evidence.col.actions")}</span>,
        cell: ({ row }) => {
          const r = row.original;
          const name = `${r.type || r.id} (${r.subject})`;
          return (
            <span className="flex items-center gap-1">
              <Button type="button" variant="ghost" size="icon-sm" aria-label={t("evidence.view", { name })} onClick={() => open(r.id)}>
                <Eye aria-hidden="true" />
              </Button>
              <Button type="button" variant="ghost" size="icon-sm" aria-label={t("evidence.download", { name })} onClick={() => onDownload(r.id)}>
                <Download aria-hidden="true" />
              </Button>
              {isAdmin ? (
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t("evidence.delete", { name })}
                  onClick={() => {
                    remove.reset();
                    setRemoving(r);
                  }}
                >
                  <Trash2 aria-hidden="true" />
                </Button>
              ) : null}
            </span>
          );
        },
      },
    ];
    body = (
      <div className="flex flex-col gap-3">
        {failedOptional.map(({ s, r }) => (
          <Alert key={String(s.query.queryKey)} variant="destructive" role="alert">
            <AlertDescription>
              <span>{t("evidence.partial", { message: r.error instanceof Error ? r.error.message : String(r.error) })}</span>
              <Button type="button" variant="outline" size="sm" className="mt-2" onClick={() => void r.refetch()}>
                {t("common.retry")}
              </Button>
            </AlertDescription>
          </Alert>
        ))}
        {subject ? (
          <p className="flex flex-wrap items-center gap-2 text-sm">
            <span>{t("evidence.filtered", { subject })}</span>
            <Button type="button" variant="link" size="sm" className="h-auto p-0" onClick={() => setParam(SUBJECT_PARAM, undefined)}>
              {t("evidence.filtered.all")}
            </Button>
          </p>
        ) : null}
        {all.length === 0 && !failedOptional.length ? (
          <Nothing title={t("evidence.empty")} hint={emptyHint} />
        ) : (
          <DataTable columns={columns} data={rows} getRowId={(r) => r.id} onRowOpen={(r) => open(r.id)} maxHeight="60vh" emptyLabel={t("evidence.noMatch")} />
        )}
      </div>
    );
  }

  return (
    <section aria-label={label} className="flex flex-col gap-3">
      {toolbar}
      {notice ? (
        <p role="status" className="text-sm text-muted-foreground">
          {notice}
        </p>
      ) : null}
      {downloadError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{t("evidence.downloadFailed", { message: downloadError })}</AlertDescription>
        </Alert>
      ) : null}
      {body}
      {openId ? (
        <EvidenceViewer
          id={openId}
          isAdmin={isAdmin}
          onClose={() => setParam(EVIDENCE_PARAM, undefined)}
          onDownload={() => onDownload(openId)}
          onDelete={(d) => {
            remove.reset();
            setRemoving({ id: d.id, type: shortType(d), subject: d.subject?.repo_path ?? "", verified: !!d.verified });
          }}
        />
      ) : null}
      <AlertDialog open={removing !== undefined} onOpenChange={(o) => !o && setRemoving(undefined)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("evidence.delete.title", { type: removing?.type || removing?.id || "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("evidence.delete.description", { subject: removing?.subject || "—" })}</AlertDialogDescription>
          </AlertDialogHeader>
          {remove.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{remove.error instanceof Error ? remove.error.message : String(remove.error)}</AlertDescription>
            </Alert>
          ) : null}
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={remove.isPending}
              onClick={(e) => {
                e.preventDefault();
                if (removing) remove.mutate(removing.id);
              }}
            >
              {t("evidence.delete.confirm")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

const ZOOMS = [75, 90, 100, 115, 130];

/** A JSON document line-capped at {@link MAX_RENDERED_LINES}; longer ones are offered as a download. */
function JsonDocument({ title, value, onDownload }: { title: string; value: unknown; onDownload: () => void }) {
  const { t } = useI18n();
  const [zoom, setZoom] = useState(2);
  const doc = viewable(value);
  const downloadButton = (
    <Button type="button" variant="outline" size="xs" onClick={onDownload}>
      <Download aria-hidden="true" />
      {t("evidence.viewer.download")}
    </Button>
  );
  if (value === undefined || value === null) return <Nothing title={t("evidence.viewer.none", { part: title })} />;
  if (doc.tooLong) {
    return (
      <div className="flex flex-col items-start gap-2">
        <Alert role="status">
          <AlertDescription>{t("evidence.viewer.tooLong", { lines: doc.lines, max: MAX_RENDERED_LINES })}</AlertDescription>
        </Alert>
        {downloadButton}
      </div>
    );
  }
  return (
    <DocumentPreview
      title={title}
      zoom={ZOOMS[zoom]}
      onZoomIn={() => setZoom((z) => Math.min(ZOOMS.length - 1, z + 1))}
      onZoomOut={() => setZoom((z) => Math.max(0, z - 1))}
      onFit={() => setZoom(2)}
      downloadSlot={downloadButton}
      metadataFooter={<span className="text-xs text-muted-foreground">{t("evidence.viewer.lines", { lines: doc.lines })}</span>}
    >
      <div style={{ fontSize: `${ZOOMS[zoom]}%` }}>
        <CodeBlock code={doc.text} language="JSON" className="max-h-[60vh] overflow-auto" />
      </div>
    </DocumentPreview>
  );
}

function signatureFields(d: EvidenceDetail, t: ReturnType<typeof useI18n>["t"], locale: string): MetadataField[] {
  const dash = (v?: string) => v || "—";
  return [
    { label: t("evidence.sig.verified"), value: d.verified ? t("evidence.verified") : t("evidence.unverified") },
    { label: t("evidence.sig.keyAlias"), value: dash(d.signing_key?.alias) },
    { label: t("evidence.sig.algorithm"), value: dash(d.signing_key?.algorithm ?? d.signature?.algorithm) },
    { label: t("evidence.sig.fingerprint"), value: dash(d.signing_key?.fingerprint ?? d.signature?.key_id) },
    { label: t("evidence.sig.signedAt"), value: formatDate(d.signature?.signed_at ?? d.created_at, locale) },
    { label: t("evidence.col.createdBy"), value: dash(d.created_by) },
  ];
}

/** The viewer drawer of one record: Predicate, Spec and Signature tabs. */
export function EvidenceViewer({
  id,
  isAdmin,
  onClose,
  onDownload,
  onDelete,
}: {
  id: string;
  isAdmin: boolean;
  onClose: () => void;
  onDownload: () => void;
  onDelete: (d: EvidenceDetail) => void;
}) {
  const { t, locale } = useI18n();
  const detail = useQuery(evidenceById(id));
  const d = detail.data;
  // The drawer is not modal (UI-GAPS 3.6): focus moves into it when it opens, Escape closes it and focus goes back to the opener.
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    ref.current?.querySelector<HTMLElement>("button")?.focus();
    return () => {
      if (opener?.isConnected) opener.focus();
    };
  }, [id]);
  const title = d ? t("evidence.viewer.title", { type: shortType(d) || d.id }) : t("evidence.viewer.loading");
  let content: ReactNode | undefined;
  if (detail.isPending) content = <Loading />;
  else if (detail.isError) content = <ErrorState error={detail.error} onRetry={() => void detail.refetch()} />;
  return (
    <div ref={ref} className="contents" onKeyDown={(k) => k.key === "Escape" && onClose()}>
      <DetailDrawer
        open
        onClose={onClose}
        title={title}
        width={560}
        chips={d ? [{ label: d.verified ? t("evidence.verified") : t("evidence.unverified"), tone: d.verified ? "teal" : "amber" }] : undefined}
        tabs={
          d
            ? [
                { id: "predicate", label: t("evidence.viewer.predicate"), content: <JsonDocument title={t("evidence.viewer.predicate")} value={d.predicate} onDownload={onDownload} /> },
                { id: "spec", label: t("evidence.viewer.spec"), content: <JsonDocument title={t("evidence.viewer.spec")} value={d.spec} onDownload={onDownload} /> },
                {
                  id: "signature",
                  label: t("evidence.viewer.signature"),
                  content: (
                    <div className="flex flex-col gap-3">
                      <MetadataPanel sections={[{ id: "signature", title: t("evidence.viewer.signature"), fields: signatureFields(d, t, locale) }]} />
                      {d.signing_key?.public_key ? <CodeBlock code={d.signing_key.public_key} language="PEM" /> : null}
                    </div>
                  ),
                },
              ]
            : undefined
        }
        footer={
          d ? (
            <>
              <Button type="button" variant="outline" size="sm" onClick={onDownload}>
                <Download aria-hidden="true" />
                {t("evidence.viewer.download")}
              </Button>
              {isAdmin ? (
                <Button type="button" variant="destructive" size="sm" onClick={() => onDelete(d)}>
                  <Trash2 aria-hidden="true" />
                  {t("evidence.delete.confirm")}
                </Button>
              ) : null}
            </>
          ) : undefined
        }
      >
        {content}
      </DetailDrawer>
    </div>
  );
}
