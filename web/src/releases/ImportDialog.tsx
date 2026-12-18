/**
 * Import of an exported release bundle archive (task 8.5), for sites without
 * a connection to the exporting one: the zip is uploaded with progress and
 * the import's answer (status, bundle and version, messages) is shown.
 */
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import { FileUpload, type FileUploadItem } from "@indentia/ui/components/file-upload";
import { ProgressBar, StatusBadge } from "@indentia/ui/ops/kpi";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { lifecycle } from "../api";
import type { ReleaseBundleImportAnswer } from "../api/types";
import { withScope } from "../app/scope";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { exportMessages, isZip } from "./exportModel";
import { bundlePath, isKnownStatus, statusVariant } from "./model";
import { bundleKeys } from "./queries";

type Imported = { fraction: number; answer?: ReleaseBundleImportAnswer };

export function ImportDialog({ project, onClose }: { project?: string; onClose: () => void }) {
  const { t } = useI18n();
  // Not `useStatusLabel`: the list page imports this dialog.
  const statusLabel = (s: string) => (isKnownStatus(s) ? t(`bundles.status.${s.toUpperCase()}` as MessageKey) : s);
  const client = useQueryClient();
  const [state, setState] = useState<Map<File, Imported>>(new Map());
  const update = (file: File, patch: Partial<Imported>) => setState((m) => new Map(m).set(file, { ...(m.get(file) ?? { fraction: 0 }), ...patch }));

  const onUpload = async (file: File) => {
    if (!isZip(file)) throw new Error(t("bundleImport.notZip"));
    const answer = await lifecycle.importArchive(file, { project, onProgress: (fraction) => update(file, { fraction }) });
    update(file, { fraction: 1, answer: answer ?? {} });
    await client.invalidateQueries({ queryKey: bundleKeys.all });
  };

  const renderItem = (item: FileUploadItem) => {
    const p = state.get(item.file);
    const answer = p?.answer;
    const messages = exportMessages(answer);
    let line: string;
    if (item.status === "error") line = item.error ?? t("bundleImport.status.error");
    else if (item.status === "done") line = t("bundleImport.status.done");
    else line = t(item.status === "uploading" ? "bundleImport.status.uploading" : "bundleImport.status.pending");
    return (
      <div className="flex min-w-0 flex-col gap-1">
        <div className="flex items-baseline justify-between gap-2">
          <span className="truncate font-medium" title={item.file.name}>
            {item.file.name}
          </span>
          <span role={item.status === "error" ? "alert" : undefined} className={item.status === "error" ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>
            <span className="sr-only">{item.file.name}: </span>
            {line}
          </span>
        </div>
        {item.status === "uploading" ? <ProgressBar value={(p?.fraction ?? 0) * 100} label={t("bundleImport.progress", { name: item.file.name })} animated /> : null}
        {item.status === "done" && answer ? (
          <div className="flex flex-wrap items-center gap-2 text-sm">
            {answer.status ? (
              <StatusBadge variant={statusVariant(answer.status)} textCase="normal">
                {statusLabel(answer.status)}
              </StatusBadge>
            ) : null}
            {answer.release_bundle_name ? (
              <Link
                to={withScope(bundlePath(answer.release_bundle_name, answer.release_bundle_version), project)}
                className="text-primary underline-offset-4 hover:underline"
              >
                {answer.release_bundle_version
                  ? t("bundleVersion.title", { name: answer.release_bundle_name, version: answer.release_bundle_version })
                  : answer.release_bundle_name}
              </Link>
            ) : null}
            {messages.map((m) => (
              <span key={m} className="text-muted-foreground">
                {m}
              </span>
            ))}
          </div>
        ) : null}
      </div>
    );
  };

  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{t("bundleImport.title")}</DialogTitle>
          <DialogDescription>{project ? t("bundleImport.hint.project", { project }) : t("bundleImport.hint")}</DialogDescription>
        </DialogHeader>
        <FileUpload
          onUpload={onUpload}
          accept={{ "application/zip": [".zip"] }}
          removable={false}
          label={t("bundleImport.drop")}
          hint={t("bundleImport.dropHint")}
          renderFileItem={renderItem}
          labels={{
            pending: t("bundleImport.status.pending"),
            uploading: t("bundleImport.status.uploading"),
            done: t("bundleImport.status.done"),
            error: t("bundleImport.status.error"),
          }}
        />
        <DialogFooter>
          <Button type="button" variant="outline" onClick={onClose}>
            {t("common.close")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
