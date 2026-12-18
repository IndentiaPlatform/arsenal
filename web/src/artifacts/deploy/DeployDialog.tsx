import { useCallback, useEffect, useId, useRef, useState } from "react";
import { FolderTree, Tags, Upload } from "lucide-react";
import { FileUpload, type FileUploadItem } from "@indentia/ui/components/file-upload";
import { ProgressBar } from "@indentia/ui/ops/kpi";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@indentia/ui/primitives/dialog";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Label } from "@indentia/ui/primitives/label";
import { Switch } from "@indentia/ui/primitives/switch";
import { artifactory, type RepositorySummary } from "../../api";
import { useI18n } from "../../i18n/i18n";
import type { MessageKey } from "../../i18n/messages";
import type { ItemChange } from "../actions/ItemActions";
import {
  acceptFor,
  CHECKSUM_DEPLOY_MIN,
  cleanFolder,
  deployPath,
  digestHex,
  draftProperties,
  gavFieldProblem,
  packageLayout,
  wantsPom,
  type DeployMode,
  type Gav,
  type PropertyDraft,
} from "./model";

/** How one dropped file is getting on. */
type Progress = {
  path: string;
  fraction: number;
  /** `linked`: created from content the server already held (no upload). */
  how?: "linked" | "uploaded";
  pomError?: string;
};

const GAV_FIELDS = ["groupId", "artifactId", "version", "classifier"] as const;
const EMPTY_GAV: Gav = { groupId: "", artifactId: "", version: "", classifier: "" };

/**
 * Deploy files into a local or federated repository. The target folder,
 * layout (Maven coordinates, Ansible/Chef archive folders, zip bundle) and
 * properties are set first; every file dropped or chosen afterwards is
 * uploaded straight away with its own progress bar. Large files try a
 * checksum deploy first and only upload when the server lacks the content.
 */
export function DeployDialog({
  repo,
  folder: initialFolder,
  onClose,
  onDeployed,
}: {
  repo: RepositorySummary;
  /** Repository-relative folder the dialog starts with ("" = repository root). */
  folder: string;
  onClose: () => void;
  /** Called on close when at least one file was deployed. */
  onDeployed: (change: ItemChange) => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const layout = packageLayout(repo.packageType);
  const [folder, setFolder] = useState(initialFolder);
  const [useLayout, setUseLayout] = useState(layout !== undefined);
  const [bundle, setBundle] = useState(false);
  const [gav, setGav] = useState<Gav>(EMPTY_GAV);
  const [pom, setPom] = useState(true);
  const [rows, setRows] = useState<PropertyDraft[]>([{ id: 0, key: "", values: "" }]);
  const nextRow = useRef(1);
  const [progress, setProgress] = useState<Map<File, Progress>>(new Map());
  const deployed = useRef<{ path: string }[]>([]);
  const aborter = useRef(new AbortController());
  useEffect(() => {
    const ctl = aborter.current;
    return () => ctl.abort();
  }, []);

  const mode: DeployMode = bundle
    ? { kind: "bundle" }
    : useLayout && layout === "maven"
      ? { kind: "maven", gav }
      : useLayout && (layout === "ansible" || layout === "chef")
        ? { kind: "archive", layout }
        : { kind: "plain" };
  const folderProblem = cleanFolder(folder).problem;
  const gavProblem = mode.kind === "maven" ? gavFieldProblem(gav) : undefined;
  const props = draftProperties(rows);
  const blocked = Boolean(folderProblem || gavProblem || props.problem);
  // A disabled FileUpload ignores drops but leaves its file input enabled and
  // unmarked; disable the input too so assistive tech knows (see UI-GAPS.md).
  // The dialog portals its content in after its own first render, so keep the node in state.
  const [dropEl, setDropEl] = useState<HTMLDivElement | null>(null);
  useEffect(() => {
    const input = dropEl?.querySelector<HTMLInputElement>('input[type="file"]');
    if (input) input.disabled = blocked;
  }, [dropEl, blocked]);

  const update = (file: File, patch: Partial<Progress>) =>
    setProgress((m) => new Map(m).set(file, { ...(m.get(file) ?? { path: "", fraction: 0 }), ...patch }));

  const targetText = (path: string) => `${repo.key}/${path}`;
  const problemText = useCallback(
    (p: string) => t(`artifacts.deploy.problem.${p}` as MessageKey),
    [t],
  );

  const onUpload = async (file: File) => {
    const target = deployPath(folder, file.name, mode);
    if (target.problem) throw new Error(problemText(target.problem));
    const signal = aborter.current.signal;
    const properties = Object.keys(props.props).length > 0 ? props.props : undefined;
    update(file, { path: target.path, fraction: 0 });
    const explode = mode.kind === "bundle";
    const [sha1, sha256] = explode
      ? [undefined, undefined]
      : await Promise.all([digestHex(file, "SHA-1"), digestHex(file, "SHA-256")]);
    let how: Progress["how"] = "uploaded";
    const linked =
      sha1 && file.size >= CHECKSUM_DEPLOY_MIN
        ? await artifactory.deployByChecksum(repo.key, target.path, { sha1, sha256 }, { properties, signal })
        : undefined;
    if (linked) how = "linked";
    else {
      await artifactory.deploy(repo.key, target.path, file, {
        properties,
        checksums: { sha1, sha256 },
        explode,
        signal,
        onProgress: (fraction) => update(file, { fraction }),
      });
    }
    let pomError: string | undefined;
    if (mode.kind === "maven" && pom && wantsPom(target.path)) {
      await artifactory.generatePom(repo.key, target.path).catch((e: unknown) => {
        pomError = e instanceof Error ? e.message : String(e);
      });
    }
    deployed.current.push({ path: target.path });
    update(file, { fraction: 1, how, pomError });
  };

  const close = () => {
    const done = deployed.current;
    if (done.length > 0) {
      const one = done.length === 1 && mode.kind !== "bundle" ? done[0] : undefined;
      onDeployed({
        message: one
          ? t("artifacts.deploy.doneOne", { path: targetText(one.path) })
          : t("artifacts.deploy.doneMany", { count: done.length, repo: repo.key }),
        to: one ? { repo: repo.key, path: one.path, folder: false } : undefined,
      });
    }
    onClose();
  };

  const renderItem = (item: FileUploadItem) => {
    const p = progress.get(item.file);
    const status =
      item.status === "error"
        ? (item.error ?? t("artifacts.deploy.status.error"))
        : item.status === "done"
          ? t(p?.how === "linked" ? "artifacts.deploy.status.linked" : "artifacts.deploy.status.done")
          : t(item.status === "uploading" ? "artifacts.deploy.status.uploading" : "artifacts.deploy.status.pending");
    return (
      <div className="flex min-w-0 flex-col gap-1">
        <div className="flex items-baseline justify-between gap-2">
          <span className="truncate font-medium" title={item.file.name}>
            {item.file.name}
          </span>
          <span
            role={item.status === "error" ? "alert" : undefined}
            className={item.status === "error" ? "text-xs text-destructive" : "text-xs text-muted-foreground"}
          >
            <span className="sr-only">{item.file.name}: </span>
            {status}
          </span>
        </div>
        {p?.path ? (
          <span className="truncate font-mono text-xs text-muted-foreground">{targetText(p.path)}</span>
        ) : null}
        {item.status === "uploading" ? (
          <ProgressBar
            value={(p?.fraction ?? 0) * 100}
            label={t("artifacts.deploy.progress", { name: item.file.name })}
            animated
          />
        ) : null}
        {p?.pomError ? (
          <span role="alert" className="text-xs text-destructive">
            {t("artifacts.deploy.pomFailed", { message: p.pomError })}
          </span>
        ) : null}
      </div>
    );
  };

  const where = cleanFolder(folder).path;
  return (
    <Dialog open onOpenChange={(o) => (o ? null : close())}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{t("artifacts.deploy.title", { repo: repo.key })}</DialogTitle>
          <DialogDescription>{t("artifacts.deploy.hint")}</DialogDescription>
        </DialogHeader>

        <FormSectionCard icon={FolderTree} title={t("artifacts.deploy.target")} description={t("artifacts.deploy.targetHint")}>
          <div className="flex flex-col gap-4">
            <Field data-invalid={!!folderProblem}>
              <FieldLabel htmlFor={`${id}-folder`}>{t("artifacts.deploy.folder")}</FieldLabel>
              <Input
                id={`${id}-folder`}
                value={folder}
                autoComplete="off"
                className="font-mono"
                placeholder={t("artifacts.deploy.folderRoot")}
                aria-invalid={!!folderProblem}
                aria-describedby={folderProblem ? `${id}-folder-err` : `${id}-folder-hint`}
                onChange={(e) => setFolder(e.target.value)}
              />
              {folderProblem ? (
                <FieldError id={`${id}-folder-err`}>{problemText("invalid")}</FieldError>
              ) : (
                <FieldDescription id={`${id}-folder-hint`}>
                  {t("artifacts.deploy.folderHint", { path: where ? `${repo.key}/${where}` : repo.key })}
                </FieldDescription>
              )}
            </Field>
            {layout ? (
              <div className="flex items-start gap-2">
                <Switch
                  id={`${id}-layout`}
                  checked={useLayout}
                  disabled={bundle}
                  onCheckedChange={setUseLayout}
                  aria-describedby={`${id}-layout-hint`}
                />
                <div className="flex flex-col gap-0.5">
                  <Label htmlFor={`${id}-layout`}>{t(`artifacts.deploy.layout.${layout}` as MessageKey)}</Label>
                  <span id={`${id}-layout-hint`} className="text-xs text-muted-foreground">
                    {t(`artifacts.deploy.layout.${layout}Hint` as MessageKey)}
                  </span>
                </div>
              </div>
            ) : null}
            {mode.kind === "maven" ? (
              <fieldset className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <legend className="sr-only">{t("artifacts.deploy.gav")}</legend>
                {GAV_FIELDS.map((f) => {
                  const invalid =
                    (f === "groupId" && (gavProblem === "groupRequired" || gavProblem === "groupInvalid")) ||
                    (f !== "groupId" && gavProblem === "segmentInvalid" && gav[f].trim() !== "");
                  return (
                    <Field key={f} data-invalid={invalid}>
                      <FieldLabel htmlFor={`${id}-${f}`}>{t(`artifacts.deploy.gav.${f}` as MessageKey)}</FieldLabel>
                      <Input
                        id={`${id}-${f}`}
                        value={gav[f]}
                        autoComplete="off"
                        className="font-mono"
                        aria-invalid={invalid}
                        aria-describedby={invalid ? `${id}-gav-err` : undefined}
                        onChange={(e) => setGav((g) => ({ ...g, [f]: e.target.value }))}
                      />
                    </Field>
                  );
                })}
                <p className="text-xs text-muted-foreground sm:col-span-2">{t("artifacts.deploy.gavHint")}</p>
                {gavProblem ? (
                  <FieldError id={`${id}-gav-err`} className="sm:col-span-2">
                    {problemText(gavProblem)}
                  </FieldError>
                ) : null}
                <div className="flex items-center gap-2 sm:col-span-2">
                  <Switch id={`${id}-pom`} checked={pom} onCheckedChange={setPom} />
                  <Label htmlFor={`${id}-pom`}>{t("artifacts.deploy.generatePom")}</Label>
                </div>
              </fieldset>
            ) : null}
            <div className="flex items-start gap-2">
              <Switch
                id={`${id}-bundle`}
                checked={bundle}
                onCheckedChange={setBundle}
                aria-describedby={`${id}-bundle-hint`}
              />
              <div className="flex flex-col gap-0.5">
                <Label htmlFor={`${id}-bundle`}>{t("artifacts.deploy.bundle")}</Label>
                <span id={`${id}-bundle-hint`} className="text-xs text-muted-foreground">
                  {t("artifacts.deploy.bundleHint")}
                </span>
              </div>
            </div>
          </div>
        </FormSectionCard>

        <FormSectionCard icon={Tags} title={t("artifacts.deploy.properties")} description={t("artifacts.deploy.propertiesHint")}>
          <ul className="flex flex-col gap-3">
            {rows.map((r, i) => {
              const problem = props.problem?.id === r.id ? props.problem.kind : undefined;
              const n = i + 1;
              return (
                <li key={r.id} className="flex flex-wrap items-end gap-2">
                  <Field className="min-w-32 flex-1" data-invalid={problem === "required" || problem === "invalid"}>
                    <FieldLabel htmlFor={`${id}-pk-${r.id}`}>{t("artifacts.deploy.propName", { n })}</FieldLabel>
                    <Input
                      id={`${id}-pk-${r.id}`}
                      value={r.key}
                      autoComplete="off"
                      aria-invalid={problem === "required" || problem === "invalid"}
                      aria-describedby={problem ? `${id}-perr-${r.id}` : undefined}
                      onChange={(e) => setRows((rs) => rs.map((x) => (x.id === r.id ? { ...x, key: e.target.value } : x)))}
                    />
                  </Field>
                  <Field className="min-w-32 flex-1" data-invalid={problem === "values"}>
                    <FieldLabel htmlFor={`${id}-pv-${r.id}`}>{t("artifacts.deploy.propValues", { n })}</FieldLabel>
                    <Input
                      id={`${id}-pv-${r.id}`}
                      value={r.values}
                      autoComplete="off"
                      aria-invalid={problem === "values"}
                      aria-describedby={problem ? `${id}-perr-${r.id}` : undefined}
                      onChange={(e) => setRows((rs) => rs.map((x) => (x.id === r.id ? { ...x, values: e.target.value } : x)))}
                    />
                  </Field>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    disabled={rows.length === 1 && !r.key && !r.values}
                    onClick={() =>
                      setRows((rs) => (rs.length === 1 ? [{ id: nextRow.current++, key: "", values: "" }] : rs.filter((x) => x.id !== r.id)))
                    }
                  >
                    {t("artifacts.deploy.propRemove", { n })}
                  </Button>
                  {problem ? (
                    <FieldError id={`${id}-perr-${r.id}`} className="basis-full">
                      {t(
                        problem === "required"
                          ? "artifacts.props.nameRequired"
                          : problem === "invalid"
                            ? "artifacts.props.nameInvalid"
                            : "artifacts.props.valuesRequired",
                      )}
                    </FieldError>
                  ) : null}
                </li>
              );
            })}
          </ul>
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="mt-3"
            onClick={() => setRows((rs) => [...rs, { id: nextRow.current++, key: "", values: "" }])}
          >
            {t("artifacts.deploy.propAdd")}
          </Button>
        </FormSectionCard>

        <FormSectionCard icon={Upload} title={t("artifacts.deploy.files")}>
          {blocked ? (
            <Alert role="alert" className="mb-3">
              <AlertDescription>{t("artifacts.deploy.blocked")}</AlertDescription>
            </Alert>
          ) : null}
          <div ref={setDropEl}>
          <FileUpload
            onUpload={onUpload}
            accept={acceptFor(useLayout ? layout : undefined, bundle)}
            disabled={blocked}
            removable={false}
            label={t("artifacts.deploy.drop")}
            hint={t(bundle ? "artifacts.deploy.dropHintBundle" : "artifacts.deploy.dropHint", {
              path: where ? `${repo.key}/${where}` : repo.key,
            })}
            labels={{
              pending: t("artifacts.deploy.status.pending"),
              uploading: t("artifacts.deploy.status.uploading"),
              done: t("artifacts.deploy.status.done"),
              error: t("artifacts.deploy.status.error"),
            }}
            renderFileItem={renderItem}
          />
          </div>
        </FormSectionCard>

        <DialogFooter>
          <Button type="button" variant="outline" onClick={close}>
            {t("common.close")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** "Deploy…" button of a writable repository; opens the dialog on the folder being browsed. */
export function DeployButton({
  repo,
  folder,
  onChanged,
}: {
  repo: RepositorySummary;
  folder: string;
  onChanged: (change: ItemChange) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button type="button" size="sm" onClick={() => setOpen(true)}>
        <Upload aria-hidden="true" />
        {t("artifacts.deploy.open")}
      </Button>
      {open ? (
        <DeployDialog repo={repo} folder={folder} onClose={() => setOpen(false)} onDeployed={onChanged} />
      ) : null}
    </>
  );
}
