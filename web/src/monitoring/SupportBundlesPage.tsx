/**
 * `/admin/monitoring/support` (task 9.6): support bundles of the server. List
 * with name, description, created and state; create one (name, description,
 * configuration, system information, logs of a date range, thread dump),
 * download its archive and delete it after confirming.
 *
 * `GET …/system/support/bundles`, `POST …/system/support/bundle`,
 * `GET …/system/support/bundle/{id}/archive`, `DELETE …/system/support/bundle/{id}`.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Download, LifeBuoy, Plus, Trash2 } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { DataTable } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { supportBundles, type SupportBundle, type SupportBundleRequest } from "../api";
import { saveFile } from "../builds/RunTabs";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { TextField } from "../repositories/fields";
import { ConfirmRemove } from "../security/keysShared";
import { message, StatusLine } from "../settings/shared";
import {
  BUNDLE_DESCRIPTION_MAX,
  BUNDLE_NAME_MAX,
  bundleFileName,
  bundleProblems,
  bundleRequest,
  bundleState,
  newBundleDraft,
  sortBundles,
  type BundleDraft,
  type BundleField,
  type BundleProblem,
  type BundleState,
} from "./logsModel";

const bundleKeys = { list: ["system", "support", "bundles"] as const };

const STATE: Record<BundleState, { variant: "success" | "warning" | "critical" | "neutral"; key: MessageKey }> = {
  ready: { variant: "success", key: "support.state.ready" },
  running: { variant: "warning", key: "support.state.running" },
  failed: { variant: "critical", key: "support.state.failed" },
  unknown: { variant: "neutral", key: "support.state.unknown" },
};

const PROBLEM_KEYS: Record<BundleField, Partial<Record<BundleProblem, MessageKey>>> = {
  name: { required: "support.problem.name", tooLong: "support.problem.nameLong", taken: "support.problem.taken" },
  description: { tooLong: "support.problem.descriptionLong" },
  dates: { required: "support.problem.dates", order: "support.problem.order", future: "support.problem.future" },
  contents: { nothing: "support.problem.nothing" },
};

export function SupportBundlesPage() {
  const { t, locale } = useI18n();
  const client = useQueryClient();
  const list = useQuery({ queryKey: bundleKeys.list, queryFn: ({ signal }) => supportBundles.list(signal), staleTime: 0 });
  const [creating, setCreating] = useState(false);
  const [removing, setRemoving] = useState<string>();
  const [done, setDone] = useState("");
  const [downloadError, setDownloadError] = useState("");

  const remove = useMutation({
    mutationFn: (id: string) => supportBundles.remove(id),
    onSuccess: async (_r, id) => {
      const b = list.data?.bundles?.find((x) => x.id === id);
      setDone(t("support.removed", { name: b?.name || id }));
      setRemoving(undefined);
      await client.invalidateQueries({ queryKey: bundleKeys.list });
    },
  });
  const download = useMutation({
    mutationFn: async (b: SupportBundle) => saveFile(await supportBundles.archive(b.id), bundleFileName(b)),
    onMutate: () => setDownloadError(""),
    onError: (e, b) => setDownloadError(t("support.download.failed", { name: b.name || b.id, reason: message(e) })),
  });
  const { reset: resetRemove } = remove;
  const { mutate: startDownload } = download;
  const downloading = download.isPending ? download.variables?.id : undefined;

  const columns = useMemo<ColumnDef<SupportBundle, unknown>[]>(
    () => [
      {
        id: "name",
        accessorFn: (b) => b.name || b.id,
        header: t("support.col.name"),
        cell: ({ row }) => (
          <div className="flex flex-col">
            <span className="font-medium">{row.original.name || row.original.id}</span>
            {row.original.description ? <span className="text-xs text-muted-foreground">{row.original.description}</span> : null}
          </div>
        ),
      },
      { id: "created", accessorFn: (b) => b.created ?? "", header: t("support.col.created"), cell: ({ row }) => formatDate(row.original.created, locale) },
      {
        id: "state",
        accessorFn: (b) => bundleState(b),
        header: t("support.col.state"),
        cell: ({ row }) => {
          const s = STATE[bundleState(row.original)];
          return (
            <StatusBadge variant={s.variant} textCase="normal">
              {t(s.key)}
            </StatusBadge>
          );
        },
      },
      {
        id: "actions",
        header: t("support.col.actions"),
        enableSorting: false,
        meta: { align: "right" },
        cell: ({ row }) => {
          const b = row.original;
          const name = b.name || b.id;
          return (
            <div className="flex justify-end gap-1">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={bundleState(b) !== "ready" || downloading === b.id}
                aria-label={t("support.download.label", { name })}
                onClick={() => startDownload(b)}
              >
                <Download aria-hidden="true" />
                {downloading === b.id ? t("support.downloading") : t("support.download")}
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                aria-label={t("support.remove.label", { name })}
                onClick={() => {
                  resetRemove();
                  setRemoving(b.id);
                }}
              >
                <Trash2 aria-hidden="true" />
                {t("keys.remove")}
              </Button>
            </div>
          );
        },
      },
    ],
    [t, locale, downloading, startDownload, resetRemove],
  );

  const createButton = (
    <Button type="button" onClick={() => setCreating(true)}>
      <Plus aria-hidden="true" />
      {t("support.create")}
    </Button>
  );
  const bundles = sortBundles(list.data?.bundles);

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (bundles.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <LifeBuoy aria-hidden="true" />
          </EmptyMedia>
          <EmptyTitle>{t("support.empty")}</EmptyTitle>
          <EmptyDescription>{t("support.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{createButton}</EmptyContent>
      </Empty>
    );
  else body = <DataTable columns={columns} data={bundles} getRowId={(b) => b.id} />;

  const removingName = list.data?.bundles?.find((b) => b.id === removing)?.name || removing || "";
  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("support.title")} description={t("support.description")} actions={list.isSuccess && bundles.length > 0 ? createButton : undefined} />
      <StatusLine text={done} />
      {downloadError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{downloadError}</AlertDescription>
        </Alert>
      ) : null}
      {body}
      {creating ? (
        <CreateBundleDialog
          taken={bundles.map((b) => b.name ?? "")}
          onClose={() => setCreating(false)}
          onCreated={async (name) => {
            setDone(t("support.created", { name }));
            setCreating(false);
            await client.invalidateQueries({ queryKey: bundleKeys.list });
          }}
        />
      ) : null}
      <ConfirmRemove
        target={removing}
        title={t("support.remove.title", { name: removingName })}
        description={t("support.remove.description")}
        mutation={remove}
        onClose={() => setRemoving(undefined)}
      />
    </section>
  );
}

function CreateBundleDialog({ taken, onClose, onCreated }: { taken: string[]; onClose: () => void; onCreated: (name: string) => void }) {
  const { t } = useI18n();
  const id = useId();
  const [draft, setDraft] = useState<BundleDraft>(() => newBundleDraft());
  const [tried, setTried] = useState(false);
  const problems = bundleProblems(draft, taken);
  const create = useMutation({ mutationFn: (body: SupportBundleRequest) => supportBundles.create(body), onSuccess: (_r, body) => onCreated(body.name) });
  const set = (p: Partial<BundleDraft>) => setDraft((d) => ({ ...d, ...p }));
  const err = (f: BundleField) => {
    const p = problems[f];
    if (!p || (p === "required" && !tried) || (f === "contents" && !tried)) return undefined;
    const key = PROBLEM_KEYS[f][p];
    return key ? t(key, { max: f === "name" ? BUNDLE_NAME_MAX : BUNDLE_DESCRIPTION_MAX }) : undefined;
  };
  const datesErr = err("dates");
  const contentsErr = err("contents");
  const check = (key: "configuration" | "system" | "logs" | "threadDump", label: MessageKey, hint: MessageKey) => (
    <label className="flex items-start gap-2 text-sm">
      <Checkbox className="mt-0.5" checked={draft[key]} onCheckedChange={(on) => set({ [key]: on === true })} aria-describedby={`${id}-${key}-hint`} />
      <span className="flex flex-col">
        <span>{t(label)}</span>
        <span id={`${id}-${key}-hint`} className="text-xs text-muted-foreground">
          {t(hint)}
        </span>
      </span>
    </label>
  );

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-xl">
        <form
          noValidate
          aria-label={t("support.create")}
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            setTried(true);
            if (Object.keys(problems).length === 0 && !create.isPending) create.mutate(bundleRequest(draft));
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("support.create")}</DialogTitle>
            <DialogDescription>{t("support.create.hint")}</DialogDescription>
          </DialogHeader>
          <TextField
            id={`${id}-name`}
            label={t("support.field.name")}
            value={draft.name}
            onChange={(v) => set({ name: v })}
            error={err("name")}
            autoComplete="off"
          />
          <TextField id={`${id}-description`} label={t("support.field.description")} value={draft.description} onChange={(v) => set({ description: v })} error={err("description")} multiline />
          <fieldset className="flex flex-col gap-3" aria-describedby={contentsErr ? `${id}-contents-err` : undefined}>
            <legend className="mb-1 text-sm font-medium">{t("support.include")}</legend>
            {check("configuration", "support.include.configuration", "support.include.configuration.hint")}
            {check("system", "support.include.system", "support.include.system.hint")}
            {check("logs", "support.include.logs", "support.include.logs.hint")}
            {draft.logs ? (
              <div className="ml-6 grid gap-3 sm:grid-cols-2">
                <Field data-invalid={datesErr ? true : undefined}>
                  <FieldLabel htmlFor={`${id}-from`}>{t("support.from")}</FieldLabel>
                  <Input
                    id={`${id}-from`}
                    type="date"
                    value={draft.from}
                    max={draft.to || undefined}
                    onChange={(e) => set({ from: e.target.value })}
                    aria-invalid={datesErr ? true : undefined}
                    aria-describedby={datesErr ? `${id}-dates-err` : undefined}
                  />
                </Field>
                <Field data-invalid={datesErr ? true : undefined}>
                  <FieldLabel htmlFor={`${id}-to`}>{t("support.to")}</FieldLabel>
                  <Input
                    id={`${id}-to`}
                    type="date"
                    value={draft.to}
                    min={draft.from || undefined}
                    onChange={(e) => set({ to: e.target.value })}
                    aria-invalid={datesErr ? true : undefined}
                    aria-describedby={datesErr ? `${id}-dates-err` : undefined}
                  />
                </Field>
                {datesErr ? (
                  <FieldError id={`${id}-dates-err`} className="sm:col-span-2">
                    {datesErr}
                  </FieldError>
                ) : null}
              </div>
            ) : null}
            {check("threadDump", "support.include.threadDump", "support.include.threadDump.hint")}
            {contentsErr ? <FieldError id={`${id}-contents-err`}>{contentsErr}</FieldError> : null}
          </fieldset>
          {create.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(create.error)}</AlertDescription>
            </Alert>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={create.isPending}>
              {create.isPending ? t("support.creating") : t("support.create.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
