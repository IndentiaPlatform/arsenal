/**
 * Export of a release bundle version (task 8.5), from the version page's
 * Actions › Export…: optional path mappings (typed or from a template), then
 * the export runs; the window follows its status and, once done, offers
 * Download (zip), Copy link and Delete archive.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Download, Plus, Trash2 } from "lucide-react";
import { useId, useRef, useState, type FormEvent } from "react";
import { ProgressBar, StatusBadge } from "@indentia/ui/ops/kpi";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Input } from "@indentia/ui/primitives/input";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { lifecycle } from "../api";
import { Refusal } from "../builds/BuildDialogs";
import { CopyButton } from "../components/CopyButton";
import { ErrorState, Loading } from "../components/State";
import { servedAll } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import {
  archiveUrl,
  exportMessages,
  exportPhase,
  exportRequest,
  MAPPING_TEMPLATES,
  mappingProblems,
  TEMPLATE_NAMES,
  type DeletedExport,
  type MappingRow,
  type MappingTemplate,
} from "./exportModel";
import { exportStatus, versionKeys } from "./queries";
import type { VersionRef } from "./VersionDialogs";

/** Exporting a version and following or deleting the export (refused on servers without Enterprise Plus). */
export const exportServed = () =>
  servedAll(
    "POST /lifecycle/api/v2/release_bundle/export/:p/:p",
    "GET /lifecycle/api/v2/release_bundle/export/:p/:p/status",
    "DELETE /lifecycle/api/v2/release_bundle/export/:p/:p",
  );

export function ExportDialog({ target, onClose, onDeleted }: { target: VersionRef; onClose: () => void; onDeleted: (deleted: DeletedExport) => void }) {
  const { t, locale } = useI18n();
  const id = useId();
  const client = useQueryClient();
  const status = useQuery({
    ...exportStatus(target.name, target.version, target.project),
    // While the export runs, follow it.
    refetchInterval: (q) => (exportPhase(q.state.data) === "running" ? 2000 : false),
  });
  const nextId = useRef(1);
  const [rows, setRows] = useState<MappingRow[]>([]);
  const [template, setTemplate] = useState<MappingTemplate | "">("");
  const [tried, setTried] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [notice, setNotice] = useState("");
  const statusKey = versionKeys.part("export", target.name, target.version, target.project);

  const start = useMutation({
    mutationFn: () => lifecycle.exportVersion(target.name, target.version, exportRequest(rows), target.project),
    onSuccess: async (answer) => {
      setNotice(t("bundleExport.started"));
      // The answer may already carry the state; the status call has the rest.
      if (answer?.status) client.setQueryData(statusKey, answer);
      await client.invalidateQueries({ queryKey: statusKey });
    },
  });
  const remove = useMutation({
    mutationFn: () => lifecycle.deleteExport(target.name, target.version, target.project),
    onSuccess: async () => {
      const was = status.data;
      setConfirmDelete(false);
      setNotice(t("bundleExport.deleted"));
      onDeleted({ exported: was?.exported, by: was?.exported_by, at: new Date().toISOString() });
      client.setQueryData(statusKey, { status: "NOT_TRIGGERED" });
      await client.invalidateQueries({ queryKey: statusKey });
    },
  });

  const problems = mappingProblems(rows);
  const add = (mapping = { input: "", output: "" }) => setRows((rs) => [...rs, { id: nextId.current++, ...mapping }]);
  const edit = (rowId: number, patch: Partial<MappingRow>) => setRows((rs) => rs.map((r) => (r.id === rowId ? { ...r, ...patch } : r)));
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTried(true);
    if (problems.size) {
      document.getElementById(`${id}-${[...problems.keys()][0]}-in`)?.focus();
      return;
    }
    start.mutate();
  };

  const phase = exportPhase(status.data);
  const url = archiveUrl(status.data, window.location.origin);
  const messages = exportMessages(status.data);
  let body;
  if (status.isPending) body = <Loading />;
  else if (status.isError) body = <ErrorState error={status.error} onRetry={() => void status.refetch()} />;
  else if (phase === "running") {
    const progress = typeof status.data.progress === "number" ? Math.max(0, Math.min(100, status.data.progress)) : undefined;
    body = (
      <div className="flex flex-col gap-2">
        <StatusBadge variant="pending" textCase="normal" className="self-start">
          {t("bundleExport.status.running")}
        </StatusBadge>
        <ProgressBar value={progress ?? 100} label={t("bundleExport.progress")} showPercent={progress !== undefined} animated />
        <p className="text-sm text-muted-foreground">{t("bundleExport.running.hint")}</p>
      </div>
    );
  } else if (phase === "done") {
    body = (
      <div className="flex flex-col gap-3">
        <StatusBadge variant="success" textCase="normal" className="self-start">
          {t("bundleExport.status.done")}
        </StatusBadge>
        <p className="text-sm">
          {status.data.exported ? t("bundleExport.done.when", { when: formatDate(status.data.exported, locale) }) : t("bundleExport.done")}
          {status.data.exported_by ? ` ${t("bundleExport.done.by", { by: status.data.exported_by })}` : ""}
        </p>
        {url ? (
          <div className="flex flex-wrap items-center gap-2">
            <Button asChild>
              <a href={url} download={`${target.name}-${target.version}.zip`}>
                <Download aria-hidden="true" />
                {t("bundleExport.download")}
              </a>
            </Button>
            <span className="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground" title={url}>
              {url}
            </span>
            <CopyButton text={url} label={t("bundleExport.copyLink")} copiedLabel={t("bundleExport.copied")} />
          </div>
        ) : (
          <p className="text-sm text-muted-foreground">{t("bundleExport.noLink")}</p>
        )}
        {confirmDelete ? (
          <div role="group" aria-labelledby={`${id}-confirm`} className="flex flex-col gap-2 rounded-md border border-destructive/40 p-3">
            <p id={`${id}-confirm`} className="text-sm">
              {t("bundleExport.delete.confirm")}
            </p>
            {remove.isError ? <Refusal error={remove.error} /> : null}
            <div className="flex flex-wrap gap-2">
              <Button type="button" variant="destructive" size="sm" disabled={remove.isPending} onClick={() => remove.mutate()}>
                {remove.isPending ? t("bundleExport.delete.busy") : t("bundleExport.delete")}
              </Button>
              <Button type="button" variant="outline" size="sm" autoFocus onClick={() => setConfirmDelete(false)}>
                {t("bundleExport.delete.keep")}
              </Button>
            </div>
          </div>
        ) : (
          <Button type="button" variant="outline" className="self-start" onClick={() => setConfirmDelete(true)}>
            <Trash2 aria-hidden="true" />
            {t("bundleExport.delete.menu")}
          </Button>
        )}
      </div>
    );
  } else {
    body = (
      <form id={`${id}-form`} onSubmit={submit} noValidate className="flex flex-col gap-3">
        {phase === "failed" ? (
          <Alert variant="destructive" role="alert">
            <AlertTitle>{t("bundleExport.failed")}</AlertTitle>
            <AlertDescription>{messages.length ? messages.join(" ") : t("bundleExport.failed.hint")}</AlertDescription>
          </Alert>
        ) : null}
        <fieldset className="flex flex-col gap-2">
          <legend className="text-sm font-medium">{t("bundleExport.mappings")}</legend>
          <p className="text-sm text-muted-foreground">{t("bundleExport.mappings.hint")}</p>
          {rows.length ? (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t("bundleExport.mapping.input")}</TableHead>
                  <TableHead>{t("bundleExport.mapping.output")}</TableHead>
                  <TableHead>
                    <span className="sr-only">{t("bundleExport.mapping.actions")}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {rows.map((r, i) => {
                  const problem = tried ? problems.get(r.id) : undefined;
                  const onInput = problem && problem !== "outputRequired";
                  return (
                    <TableRow key={r.id}>
                      <TableCell className="align-top">
                        <Input
                          id={`${id}-${r.id}-in`}
                          value={r.input}
                          className="font-mono"
                          autoComplete="off"
                          aria-label={t("bundleExport.mapping.inputOf", { n: i + 1 })}
                          aria-invalid={!!onInput}
                          aria-describedby={problem ? `${id}-${r.id}-err` : undefined}
                          onChange={(e) => edit(r.id, { input: e.target.value })}
                        />
                        {problem ? (
                          <p id={`${id}-${r.id}-err`} className="pt-1 text-xs text-destructive">
                            {t(`bundleExport.problem.${problem}` as MessageKey)}
                          </p>
                        ) : null}
                      </TableCell>
                      <TableCell className="align-top">
                        <Input
                          value={r.output}
                          className="font-mono"
                          autoComplete="off"
                          aria-label={t("bundleExport.mapping.outputOf", { n: i + 1 })}
                          aria-invalid={problem === "outputRequired"}
                          aria-describedby={problem ? `${id}-${r.id}-err` : undefined}
                          onChange={(e) => edit(r.id, { output: e.target.value })}
                        />
                      </TableCell>
                      <TableCell className="align-top">
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon-sm"
                          aria-label={t("bundleExport.mapping.remove", { n: i + 1 })}
                          title={t("bundleExport.mapping.remove", { n: i + 1 })}
                          onClick={() => setRows((rs) => rs.filter((x) => x.id !== r.id))}
                        >
                          <Trash2 aria-hidden="true" />
                        </Button>
                      </TableCell>
                    </TableRow>
                  );
                })}
              </TableBody>
            </Table>
          ) : (
            <p className="text-sm text-muted-foreground">{t("bundleExport.mappings.none")}</p>
          )}
          <div className="flex flex-wrap items-end gap-2">
            <Button type="button" variant="outline" size="sm" onClick={() => add()}>
              <Plus aria-hidden="true" />
              {t("bundleExport.mapping.add")}
            </Button>
            <div className="flex flex-col gap-1">
              <Label htmlFor={`${id}-template`}>{t("bundleExport.template")}</Label>
              <div className="flex gap-2">
                <NativeSelect id={`${id}-template`} size="sm" value={template} onChange={(e) => setTemplate(e.target.value as MappingTemplate | "")}>
                  <NativeSelectOption value="">{t("bundleExport.template.pick")}</NativeSelectOption>
                  {TEMPLATE_NAMES.map((n) => (
                    <NativeSelectOption key={n} value={n}>
                      {t(`bundleExport.template.${n}` as MessageKey)}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={!template}
                  onClick={() => {
                    if (template) add({ ...MAPPING_TEMPLATES[template] });
                    setTemplate("");
                  }}
                >
                  {t("bundleExport.template.add")}
                </Button>
              </div>
            </div>
          </div>
        </fieldset>
        {start.isError ? <Refusal error={start.error} /> : null}
      </form>
    );
  }

  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t("bundleExport.title", { name: target.name, version: target.version })}</DialogTitle>
          <DialogDescription>{t("bundleExport.hint")}</DialogDescription>
        </DialogHeader>
        <p role="status" className="text-sm text-muted-foreground empty:hidden">
          {notice}
        </p>
        {body}
        <DialogFooter>
          <Button type="button" variant="outline" onClick={onClose}>
            {t("common.close")}
          </Button>
          {status.isSuccess && (phase === "none" || phase === "failed") ? (
            <Button type="submit" form={`${id}-form`} disabled={start.isPending}>
              {start.isPending ? t("bundleExport.starting") : phase === "failed" ? t("bundleExport.retry") : t("bundleExport.start")}
            </Button>
          ) : null}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
