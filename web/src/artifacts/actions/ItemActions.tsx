import { useId, useMemo, useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ChevronDown, Copy, Download, FolderInput, Layers, Trash2 } from "lucide-react";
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
import { Button, buttonVariants } from "@indentia/ui/primitives/button";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@indentia/ui/primitives/dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@indentia/ui/primitives/dropdown-menu";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOptGroup, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Switch } from "@indentia/ui/primitives/switch";
import { artifactory, artifactoryPaths, buildUrl, queries, type CopyMoveMessage, type RepositorySummary } from "../../api";
import { Loading } from "../../components/State";
import { useI18n } from "../../i18n/i18n";
import { repoClass } from "../adapter";
import type { DockerTag } from "../details/packageModel";
import { cleanTargetPath, itemActions, parentOf, targetRepositories } from "./model";

/** What changed, and where the browser should go next (else it stays and refreshes). */
export type ItemChange = { message: string; to?: { repo: string; path: string; folder: boolean } };

type Source = { repoKey: string; storageRepo: string; packageType: string; path: string; isFile: boolean };

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));
const nameOf = (path: string) => path.split("/").pop() ?? path;

function Messages({ messages }: { messages: CopyMoveMessage[] }) {
  return (
    <ul className="flex flex-col gap-1 text-xs">
      {messages.map((m, i) => (
        <li key={i}>
          <span className="font-mono text-muted-foreground">{m.level ?? "INFO"}</span> {m.message}
        </li>
      ))}
    </ul>
  );
}

/** Copy or move: target repository and path, suppress-layouts option, dry run first if wanted. */
function TransferDialog({
  op,
  source,
  onClose,
  onDone,
}: {
  op: "copy" | "move";
  source: Source;
  onClose: () => void;
  onDone: (change: ItemChange) => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const repos = useQuery(queries.repositories({}));
  const targets = useMemo(
    () => targetRepositories(repos.data?.items ?? [], source.packageType),
    [repos.data, source.packageType],
  );
  const same = (r: RepositorySummary) => r.packageType.toLowerCase() === source.packageType.toLowerCase();
  const groups = [
    { label: t("artifacts.actions.sameType", { type: source.packageType }), repos: targets.filter(same) },
    { label: t("artifacts.actions.otherTypes"), repos: targets.filter((r) => !same(r)) },
  ].filter((g) => g.repos.length > 0);
  const [toRepo, setToRepo] = useState<string | null>(null);
  const chosen = toRepo ?? (targets.some((r) => r.key === source.repoKey) ? source.repoKey : (targets[0]?.key ?? null));
  const [toPath, setToPath] = useState(source.path);
  const [suppress, setSuppress] = useState(false);
  const [touched, setTouched] = useState(false);
  const [preview, setPreview] = useState<CopyMoveMessage[] | null>(null);
  const target = cleanTargetPath(toPath);

  const run = useMutation({
    mutationFn: (dry: boolean) =>
      artifactory[op](source.storageRepo, source.path, chosen ?? "", target.path, { dry, suppressLayouts: suppress }),
    onSuccess: (res, dry) => {
      if (dry) {
        setPreview(res.messages);
        return;
      }
      const vars = { from: `${source.repoKey}/${source.path}`, to: `${chosen}/${target.path}` };
      onDone({
        message: t(op === "copy" ? "artifacts.actions.copied" : "artifacts.actions.moved", vars),
        to: op === "move" ? { repo: chosen ?? "", path: target.path, folder: !source.isFile } : undefined,
      });
    },
  });
  const start = (dry: boolean) => {
    setTouched(true);
    setPreview(null);
    if (target.problem || !chosen) return;
    run.mutate(dry);
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    start(false);
  };
  const pathError = touched && target.problem;
  const title = t(op === "copy" ? "artifacts.actions.copyTitle" : "artifacts.actions.moveTitle", { name: nameOf(source.path) });

  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")}>
        <form onSubmit={submit} noValidate className="flex flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{title}</DialogTitle>
            <DialogDescription>
              {t("artifacts.actions.transferHint", { path: `${source.repoKey}/${source.path}` })}
            </DialogDescription>
          </DialogHeader>
          {repos.isPending ? <Loading /> : null}
          {repos.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{errorText(repos.error)}</AlertDescription>
            </Alert>
          ) : null}
          {repos.isSuccess && targets.length === 0 ? (
            <Alert role="alert">
              <AlertDescription>{t("artifacts.actions.noTargets")}</AlertDescription>
            </Alert>
          ) : null}
          {repos.isSuccess && targets.length > 0 ? (
            <>
              <Field>
                <FieldLabel htmlFor={`${id}-repo`}>{t("artifacts.actions.targetRepo")}</FieldLabel>
                {/* Not the library Combobox: its popup portals outside the modal dialog (see UI-GAPS.md). */}
                <NativeSelect
                  id={`${id}-repo`}
                  value={chosen ?? ""}
                  aria-describedby={`${id}-repo-hint`}
                  className="w-full"
                  onChange={(e) => {
                    setToRepo(e.target.value);
                    setPreview(null);
                  }}
                >
                  {groups.map((g) => (
                    <NativeSelectOptGroup key={g.label} label={g.label}>
                      {g.repos.map((r) => (
                        <NativeSelectOption key={r.key} value={r.key}>
                          {r.key}
                        </NativeSelectOption>
                      ))}
                    </NativeSelectOptGroup>
                  ))}
                </NativeSelect>
                <FieldDescription id={`${id}-repo-hint`}>{t("artifacts.actions.targetRepoHint")}</FieldDescription>
              </Field>
              <Field data-invalid={!!pathError}>
                <FieldLabel htmlFor={`${id}-path`}>{t("artifacts.actions.targetPath")}</FieldLabel>
                <Input
                  id={`${id}-path`}
                  value={toPath}
                  autoComplete="off"
                  className="font-mono"
                  aria-invalid={!!pathError}
                  aria-describedby={pathError ? `${id}-path-err` : undefined}
                  onChange={(e) => {
                    setToPath(e.target.value);
                    setPreview(null);
                  }}
                />
                {pathError ? (
                  <FieldError id={`${id}-path-err`}>
                    {t(target.problem === "required" ? "artifacts.actions.pathRequired" : "artifacts.actions.pathInvalid")}
                  </FieldError>
                ) : null}
              </Field>
              <div className="flex items-center gap-2">
                <Switch id={`${id}-suppress`} checked={suppress} onCheckedChange={setSuppress} />
                <Label htmlFor={`${id}-suppress`}>{t("artifacts.actions.suppressLayouts")}</Label>
              </div>
            </>
          ) : null}
          <div role="status" aria-live="polite">
            {preview ? (
              <div className="rounded-md border p-3">
                <p className="mb-1 text-xs font-medium">{t("artifacts.actions.dryRunResult")}</p>
                <Messages messages={preview} />
              </div>
            ) : null}
          </div>
          {run.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{errorText(run.error)}</AlertDescription>
            </Alert>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="button" variant="secondary" disabled={run.isPending || !chosen} onClick={() => start(true)}>
              {t("artifacts.actions.dryRun")}
            </Button>
            <Button type="submit" disabled={run.isPending || !chosen}>
              {t(op === "copy" ? "artifacts.actions.copy" : "artifacts.actions.move")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** Confirmation of a delete; for a multi-arch tag it lists every architecture that goes with it. */
function DeleteDialog({
  source,
  docker,
  onClose,
  onDone,
}: {
  source: Source;
  docker?: { tag: DockerTag; platforms: string[] };
  onClose: () => void;
  onDone: (change: ItemChange) => void;
}) {
  const { t } = useI18n();
  const full = `${source.repoKey}/${source.path}`;
  const remove = useMutation({
    mutationFn: () =>
      docker
        ? artifactory.deleteDockerTag(source.storageRepo, docker.tag.image, docker.tag.tag)
        : artifactory.deleteItem(source.storageRepo, source.path, !source.isFile),
    onSuccess: () =>
      onDone({
        message: t("artifacts.actions.deleted", { path: full }),
        to: { repo: source.repoKey, path: parentOf(docker ? docker.tag.folder : source.path), folder: true },
      }),
  });
  let hint: string;
  if (docker) hint = t("artifacts.actions.deleteTagHint", { tag: `${docker.tag.image}:${docker.tag.tag}`, count: docker.platforms.length });
  else hint = t(source.isFile ? "artifacts.actions.deleteFileHint" : "artifacts.actions.deleteFolderHint", { path: full });
  return (
    <AlertDialog open onOpenChange={(o) => (o ? null : onClose())}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("artifacts.actions.deleteTitle", { name: nameOf(source.path) })}</AlertDialogTitle>
          <AlertDialogDescription>{hint}</AlertDialogDescription>
        </AlertDialogHeader>
        {docker ? (
          <ul aria-label={t("artifacts.actions.architectures")} className="list-disc pl-6 font-mono text-sm">
            {docker.platforms.map((p) => (
              <li key={p}>{p}</li>
            ))}
          </ul>
        ) : null}
        {remove.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{errorText(remove.error)}</AlertDescription>
          </Alert>
        ) : null}
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            disabled={remove.isPending}
            onClick={(e) => {
              // Stay open until the server answered, so an error can be shown.
              e.preventDefault();
              remove.mutate();
            }}
          >
            {t("artifacts.actions.delete")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

/** Pick sub-folders (versions) of a package folder and delete them. */
function DeleteVersionsDialog({
  source,
  versions,
  onClose,
  onDone,
}: {
  source: Source;
  versions: string[];
  onClose: () => void;
  onDone: (change: ItemChange) => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const client = useQueryClient();
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [deleted, setDeleted] = useState<string[]>([]);
  const [failures, setFailures] = useState<{ version: string; message: string }[]>([]);
  const [touched, setTouched] = useState(false);
  const left = versions.filter((v) => !deleted.includes(v));

  const finish = (gone: string[]) =>
    onDone({ message: t("artifacts.actions.versionsDeleted", { count: gone.length, path: `${source.repoKey}/${source.path}` }) });
  const run = useMutation({
    mutationFn: async () => {
      const gone: string[] = [];
      const failed: { version: string; message: string }[] = [];
      for (const v of left.filter((x) => picked.has(x))) {
        try {
          await artifactory.deleteItem(source.storageRepo, `${source.path}/${v}`, true);
          gone.push(v);
        } catch (e) {
          failed.push({ version: v, message: errorText(e) });
        }
      }
      return { gone, failed };
    },
    onSuccess: ({ gone, failed }) => {
      const all = [...deleted, ...gone];
      setDeleted(all);
      setFailures(failed);
      setPicked(new Set(failed.map((f) => f.version)));
      void client.invalidateQueries({ queryKey: ["storage", source.storageRepo] });
      if (failed.length === 0) finish(all);
    },
  });
  const close = () => {
    if (deleted.length > 0) finish(deleted);
    else onClose();
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (picked.size === 0) return;
    run.mutate();
  };
  const toggle = (v: string, on: boolean) =>
    setPicked((prev) => {
      const next = new Set(prev);
      if (on) next.add(v);
      else next.delete(v);
      return next;
    });

  return (
    <Dialog open onOpenChange={(o) => (o ? null : close())}>
      <DialogContent closeLabel={t("common.close")}>
        <form onSubmit={submit} noValidate className="flex flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{t("artifacts.actions.versionsTitle", { name: nameOf(source.path) })}</DialogTitle>
            <DialogDescription>{t("artifacts.actions.versionsHint", { path: `${source.repoKey}/${source.path}` })}</DialogDescription>
          </DialogHeader>
          <fieldset
            className="flex max-h-64 flex-col gap-2 overflow-auto"
            aria-describedby={touched && picked.size === 0 ? `${id}-err` : undefined}
          >
            <legend className="sr-only">{t("artifacts.actions.versions")}</legend>
            {left.map((v) => (
              <div key={v} className="flex items-center gap-2">
                <Checkbox id={`${id}-${v}`} checked={picked.has(v)} onCheckedChange={(c) => toggle(v, c === true)} />
                <Label htmlFor={`${id}-${v}`} className="font-mono">
                  {v}
                </Label>
              </div>
            ))}
          </fieldset>
          {touched && picked.size === 0 ? (
            <FieldError id={`${id}-err`}>{t("artifacts.actions.versionsRequired")}</FieldError>
          ) : null}
          {failures.length > 0 ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>
                <p>{t("artifacts.actions.versionsPartial", { done: deleted.length, failed: failures.length })}</p>
                <ul className="list-disc pl-5">
                  {failures.map((f) => (
                    <li key={f.version}>
                      <span className="font-mono">{f.version}</span>: {f.message}
                    </li>
                  ))}
                </ul>
              </AlertDescription>
            </Alert>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={close}>
              {deleted.length > 0 ? t("common.close") : t("common.cancel")}
            </Button>
            <Button type="submit" variant="destructive" disabled={run.isPending}>
              {t("artifacts.actions.deleteSelected", { count: picked.size })}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

type Open = "copy" | "move" | "delete" | "versions" | null;

/**
 * Download link and the Actions menu of the selected file or folder: copy,
 * move, delete, delete versions, and delete of a multi-arch tag with all its
 * architectures (admins only, container API). Which actions show depends on
 * the repository class (see `itemActions`); the server still checks the
 * user's rights and its refusals show inside the dialogs.
 */
export function ItemActions({
  repo,
  storageRepo,
  path,
  isFile,
  stored,
  isAdmin,
  dockerTag,
  platforms,
  onChanged,
}: {
  repo: RepositorySummary;
  storageRepo: string;
  path: string;
  isFile: boolean;
  stored: boolean;
  isAdmin: boolean;
  /** The selection is this container tag. */
  dockerTag?: DockerTag;
  /** Architectures of a multi-arch tag (its manifest list), if it is one. */
  platforms?: string[];
  onChanged: (change: ItemChange) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState<Open>(null);
  const cls = repoClass(repo);
  const children = useQuery({ ...queries.storage(storageRepo, path), enabled: !isFile && !!path });
  const versions = (children.data?.children ?? []).filter((c) => c.folder).map((c) => c.uri.replace(/^\//, ""));
  const multiArch = !!dockerTag && !!platforms;
  const actions = itemActions({
    cls,
    path,
    isFile,
    stored,
    isAdmin,
    multiArch,
    hasSubfolders: versions.length > 0,
  });
  const source: Source = { repoKey: repo.key, storageRepo, packageType: repo.packageType, path, isFile };
  const done = (change: ItemChange) => {
    setOpen(null);
    onChanged(change);
  };
  const close = () => setOpen(null);
  const any = actions.copy || actions.move || actions.delete || actions.deleteVersions;
  if (!actions.download && !any) return null;
  const name = nameOf(path);

  return (
    <div role="toolbar" aria-label={t("artifacts.actions.toolbar", { name })} className="flex flex-wrap gap-2 px-3">
      {actions.download ? (
        <a
          href={
            buildUrl(actions.download === "file" ? artifactoryPaths.file(repo.key, path) : artifactoryPaths.archive(repo.key, path))
          }
          download={actions.download === "file" ? name : `${name}.zip`}
          className={buttonVariants({ variant: "outline", size: "sm" })}
        >
          <Download aria-hidden="true" />
          {t(actions.download === "file" ? "artifacts.actions.download" : "artifacts.actions.downloadZip")}
        </a>
      ) : null}
      {any ? (
        <DropdownMenu modal={false}>
          <DropdownMenuTrigger asChild>
            <Button type="button" variant="outline" size="sm">
              {t("artifacts.actions.menu")}
              <ChevronDown aria-hidden="true" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start">
            {actions.copy ? (
              <DropdownMenuItem onSelect={() => setOpen("copy")}>
                <Copy aria-hidden="true" />
                {t("artifacts.actions.copyItem")}
              </DropdownMenuItem>
            ) : null}
            {actions.move ? (
              <DropdownMenuItem onSelect={() => setOpen("move")}>
                <FolderInput aria-hidden="true" />
                {t("artifacts.actions.moveItem")}
              </DropdownMenuItem>
            ) : null}
            {(actions.copy || actions.move) && (actions.delete || actions.deleteVersions) ? <DropdownMenuSeparator /> : null}
            {actions.deleteVersions ? (
              <DropdownMenuItem variant="destructive" onSelect={() => setOpen("versions")}>
                <Layers aria-hidden="true" />
                {t("artifacts.actions.deleteVersionsItem")}
              </DropdownMenuItem>
            ) : null}
            {actions.delete ? (
              <DropdownMenuItem variant="destructive" onSelect={() => setOpen("delete")}>
                <Trash2 aria-hidden="true" />
                {t(actions.delete === "docker" ? "artifacts.actions.deleteTagItem" : "artifacts.actions.deleteItem")}
              </DropdownMenuItem>
            ) : null}
          </DropdownMenuContent>
        </DropdownMenu>
      ) : null}
      {open === "copy" || open === "move" ? <TransferDialog op={open} source={source} onClose={close} onDone={done} /> : null}
      {open === "delete" ? (
        <DeleteDialog
          source={source}
          docker={actions.delete === "docker" && dockerTag && platforms ? { tag: dockerTag, platforms } : undefined}
          onClose={close}
          onDone={done}
        />
      ) : null}
      {open === "versions" ? (
        <DeleteVersionsDialog source={source} versions={versions} onClose={close} onDone={done} />
      ) : null}
    </div>
  );
}
