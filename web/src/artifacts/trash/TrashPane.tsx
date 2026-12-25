import { useEffect, useId, useMemo, useState, type FormEvent } from "react";
import { useMutation, useQueries, useQuery } from "@tanstack/react-query";
import { File, Folder, RotateCcw, Trash2 } from "lucide-react";
import { MetadataPanel, TreeTable, type MetadataField, type TreeTableNode } from "@indentia/ui/ops/data";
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
import { Button } from "@indentia/ui/primitives/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@indentia/ui/primitives/dialog";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { RadioGroup, RadioGroupItem } from "@indentia/ui/primitives/radio-group";
import { ScrollArea } from "@indentia/ui/primitives/scroll-area";
import { artifactory, queries, TRASH_REPO, type ItemProperties } from "../../api";
import { ErrorState, Loading } from "../../components/State";
import { useI18n } from "../../i18n/i18n";
import type { ItemChange } from "../actions/ItemActions";
import { parentOf, targetRepositories } from "../actions/model";
import { originalLocation, restoreTarget, trashFacts, type TrashFacts } from "./model";
import { served } from "../../api/served";

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));
const nameOf = (path: string) => path.split("/").pop() ?? path;

function useDate() {
  const { locale } = useI18n();
  return (d?: Date) => (d ? d.toLocaleString(locale === "nl" ? "nl-NL" : "en-GB") : "—");
}

/** Restore to the original place or to another repository and path. */
function RestoreDialog({
  item,
  facts,
  onClose,
  onDone,
}: {
  item: string;
  facts: TrashFacts;
  onClose: () => void;
  onDone: (message: string) => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const repos = useQuery(queries.repositories({}));
  const targets = useMemo(() => targetRepositories(repos.data?.items ?? [], ""), [repos.data]);
  const [mode, setMode] = useState<"original" | "other">("original");
  const [repo, setRepo] = useState<string | null>(null);
  const chosen = repo ?? (targets.some((r) => r.key === facts.repo) ? facts.repo : (targets[0]?.key ?? ""));
  const [path, setPath] = useState(facts.path || nameOf(item));
  const [touched, setTouched] = useState(false);
  const target = restoreTarget(chosen, path);
  const original = originalLocation(facts);

  const restore = useMutation({
    mutationFn: (to?: string) => artifactory.trashRestore(item, to),
    onSuccess: (_r, to) => onDone(t("trash.restored", { from: item, to: to ?? original })),
  });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (mode === "original") restore.mutate(undefined);
    else if (target.to) restore.mutate(target.to);
  };
  const pathError = touched && mode === "other" && (target.problem === "required" || target.problem === "invalid");

  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")}>
        <form onSubmit={submit} noValidate className="flex flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{t("trash.restoreTitle", { name: nameOf(item) })}</DialogTitle>
            <DialogDescription>{t("trash.restoreHint")}</DialogDescription>
          </DialogHeader>
          <RadioGroup
            value={mode}
            onValueChange={(v) => setMode(v === "other" ? "other" : "original")}
            aria-label={t("trash.restoreTo")}
          >
            <div className="flex items-center gap-2">
              <RadioGroupItem id={`${id}-original`} value="original" />
              <Label htmlFor={`${id}-original`}>
                {t("trash.toOriginal")} <span className="font-mono text-xs text-muted-foreground">{original}</span>
              </Label>
            </div>
            <div className="flex items-center gap-2">
              <RadioGroupItem id={`${id}-other`} value="other" />
              <Label htmlFor={`${id}-other`}>{t("trash.toOther")}</Label>
            </div>
          </RadioGroup>
          {mode === "other" ? (
            <>
              {repos.isPending ? <Loading /> : null}
              {repos.isError ? (
                <Alert variant="destructive" role="alert">
                  <AlertDescription>{errorText(repos.error)}</AlertDescription>
                </Alert>
              ) : null}
              {repos.isSuccess && targets.length === 0 ? (
                <Alert role="alert">
                  <AlertDescription>{t("trash.noTargets")}</AlertDescription>
                </Alert>
              ) : null}
              {repos.isSuccess && targets.length > 0 ? (
                <>
                  <Field>
                    <FieldLabel htmlFor={`${id}-repo`}>{t("artifacts.actions.targetRepo")}</FieldLabel>
                    {/* Not the library Combobox: its popup portals outside the modal dialog (see UI-GAPS.md). */}
                    <NativeSelect id={`${id}-repo`} value={chosen} className="w-full" onChange={(e) => setRepo(e.target.value)}>
                      {targets.map((r) => (
                        <NativeSelectOption key={r.key} value={r.key}>
                          {r.key}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                    <FieldDescription>{t("trash.targetRepoHint")}</FieldDescription>
                  </Field>
                  <Field data-invalid={pathError}>
                    <FieldLabel htmlFor={`${id}-path`}>{t("artifacts.actions.targetPath")}</FieldLabel>
                    <Input
                      id={`${id}-path`}
                      value={path}
                      autoComplete="off"
                      className="font-mono"
                      aria-invalid={pathError}
                      aria-describedby={pathError ? `${id}-path-err` : undefined}
                      onChange={(e) => setPath(e.target.value)}
                    />
                    {pathError ? (
                      <FieldError id={`${id}-path-err`}>
                        {t(target.problem === "required" ? "artifacts.actions.pathRequired" : "artifacts.actions.pathInvalid")}
                      </FieldError>
                    ) : null}
                  </Field>
                </>
              ) : null}
            </>
          ) : null}
          {restore.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{errorText(restore.error)}</AlertDescription>
            </Alert>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={restore.isPending || (mode === "other" && !chosen)}>
              {t("trash.restore")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** A confirmation that stays open until the server answered, so a refusal shows inside it. */
function ConfirmDialog({
  title,
  description,
  action,
  run,
  onClose,
  onDone,
}: {
  title: string;
  description: string;
  action: string;
  run: () => Promise<unknown>;
  onClose: () => void;
  onDone: () => void;
}) {
  const { t } = useI18n();
  const mutation = useMutation({ mutationFn: run, onSuccess: onDone });
  return (
    <AlertDialog open onOpenChange={(o) => (o ? null : onClose())}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{title}</AlertDialogTitle>
          <AlertDialogDescription>{description}</AlertDialogDescription>
        </AlertDialogHeader>
        {mutation.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{errorText(mutation.error)}</AlertDescription>
          </Alert>
        ) : null}
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            disabled={mutation.isPending}
            onClick={(e) => {
              e.preventDefault();
              mutation.mutate();
            }}
          >
            {action}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

/**
 * Restore and Delete permanently for one item of the trash can. `selected`:
 * the item is the one the browser shows, so after the action the browser goes
 * to its parent folder.
 */
function TrashItemActions({
  item,
  facts,
  selected,
  compact,
  onChanged,
}: {
  item: string;
  facts: TrashFacts;
  selected: boolean;
  compact?: boolean;
  onChanged: (change: ItemChange) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState<"restore" | "delete" | null>(null);
  const name = nameOf(item);
  const done = (message: string) => {
    setOpen(null);
    onChanged({ message, to: selected ? { repo: TRASH_REPO, path: parentOf(item), folder: true } : undefined });
  };
  return (
    <div role="toolbar" aria-label={t("trash.actionsFor", { name })} className="flex flex-wrap gap-1">
      <Button
        type="button"
        size={compact ? "xs" : "sm"}
        variant="outline"
        aria-label={compact ? t("trash.restoreItem", { name }) : undefined}
        onClick={() => setOpen("restore")}
      >
        <RotateCcw aria-hidden="true" />
        {t("trash.restoreMenu")}
      </Button>
      <Button
        type="button"
        size={compact ? "xs" : "sm"}
        variant="outline"
        aria-label={compact ? t("trash.deleteItem", { name }) : undefined}
        onClick={() => setOpen("delete")}
      >
        <Trash2 aria-hidden="true" />
        {t("trash.deleteMenu")}
      </Button>
      {open === "restore" ? <RestoreDialog item={item} facts={facts} onClose={() => setOpen(null)} onDone={done} /> : null}
      {open === "delete" ? (
        <ConfirmDialog
          title={t("trash.deleteTitle", { name })}
          description={t("trash.deleteHint", { path: item })}
          action={t("trash.delete")}
          run={() => artifactory.trashClean(item)}
          onClose={() => setOpen(null)}
          onDone={() => done(t("trash.deleted", { path: item }))}
        />
      ) : null}
    </div>
  );
}

/** Items of a trash folder with where they came from, when they were deleted and their actions. */
function DeletedItems({ folder, onChanged }: { folder: string; onChanged: (change: ItemChange) => void }) {
  const { t } = useI18n();
  const date = useDate();
  const listing = useQuery(queries.storage(TRASH_REPO, folder));
  const children = useMemo(
    () => (listing.data?.children ?? []).map((c) => ({ path: [folder, c.uri.replace(/^\/+/, "")].filter(Boolean).join("/"), folder: c.folder })),
    [listing.data, folder],
  );
  const props = useQueries({ queries: children.map((c) => queries.properties(TRASH_REPO, c.path)) });

  if (listing.isPending) return <Loading />;
  if (listing.isError) return <ErrorState error={listing.error} onRetry={() => listing.refetch()} />;
  if (children.length === 0) {
    return (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t(folder ? "trash.emptyFolder" : "trash.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("trash.empty.description")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  }
  const nodes: TreeTableNode[] = children.map((c, i) => {
    const facts = trashFacts(c.path, (props[i]?.data ?? {}) as ItemProperties);
    const Icon = c.folder ? Folder : File;
    return {
      id: c.path,
      cells: [
        <span key="n" className="inline-flex items-center gap-1">
          <Icon aria-hidden="true" className="size-3.5" />
          {nameOf(c.path)}
        </span>,
        <span key="o" className="font-mono">{originalLocation(facts)}</span>,
        props[i]?.isPending ? t("common.loading") : date(facts.deletedAt),
        <TrashItemActions key="a" item={c.path} facts={facts} selected={false} compact onChanged={onChanged} />,
      ],
    };
  });
  return (
    <section aria-label={t("trash.items")} className="px-3">
      <h3 className="mb-1 text-xs font-semibold">{t("trash.items")}</h3>
      <TreeTable
        columns={[
          { id: "name", label: t("trash.col.name") },
          { id: "original", label: t("trash.col.original") },
          { id: "deleted", label: t("trash.col.deleted") },
          { id: "actions", label: t("trash.col.actions") },
        ]}
        nodes={nodes}
      />
    </section>
  );
}

/**
 * Details pane of the trash can: what it is, Empty trash (admins), and for
 * the folder or item shown its original place, deletion date and who deleted
 * it, with Restore and Delete permanently; a folder lists its deleted items.
 */
export function TrashPane({
  path,
  isFile,
  onFolder,
  onChanged,
}: {
  /** Path inside the trash can without leading or trailing slash ("" = its root). */
  path: string;
  isFile: boolean;
  onFolder: () => void;
  onChanged: (change: ItemChange) => void;
}) {
  const { t } = useI18n();
  const date = useDate();
  const me = useQuery(queries.me());
  const isAdmin = me.data?.is_admin === true;
  const item = useQuery({ ...queries.storage(TRASH_REPO, path), enabled: isFile });
  const isFolder = isFile && item.data?.children !== undefined;
  useEffect(() => {
    if (isFolder) onFolder();
  }, [isFolder, onFolder]);
  const props = useQuery({ ...queries.properties(TRASH_REPO, path), enabled: path !== "" });
  const facts = trashFacts(path, props.data ?? {});
  const [emptying, setEmptying] = useState(false);

  const fields: MetadataField[] = [
    { label: t("trash.col.name"), value: nameOf(path) },
    { label: t("trash.col.original"), value: originalLocation(facts) },
    { label: t("trash.col.deleted"), value: props.isPending ? t("common.loading") : date(facts.deletedAt) },
    ...(facts.deletedBy ? [{ label: t("trash.deletedBy"), value: facts.deletedBy }] : []),
  ];

  return (
    <ScrollArea className="h-full">
      <section aria-label={t("artifacts.details")} className="flex flex-col gap-3 pb-3">
        <div className="flex flex-col gap-2 px-3 pt-3">
          <h2 className="text-sm font-semibold">{t("trash.title")}</h2>
          <p className="text-xs text-muted-foreground">{t("trash.about")}</p>
          {/* Emptying the whole trash: admins, at the root, on a server that routes it. */}
          {isAdmin && path === "" && served("POST /artifactory/api/trash/empty") ? (
            <div>
              <Button type="button" size="sm" variant="destructive" onClick={() => setEmptying(true)}>
                <Trash2 aria-hidden="true" />
                {t("trash.emptyMenu")}
              </Button>
            </div>
          ) : null}
        </div>
        {path ? (
          <>
            <MetadataPanel sections={[{ id: "deleted", title: t("trash.item"), fields }]} />
            {props.isError ? <ErrorState error={props.error} onRetry={() => props.refetch()} /> : null}
            {/* `item` shares its cache entry with the folder listing below; only a file shows its error here. */}
            {isFile && item.isError ? <ErrorState error={item.error} onRetry={() => item.refetch()} /> : null}
            {!isFile || item.isSuccess ? (
              <div className="px-3">
                <TrashItemActions item={path} facts={facts} selected onChanged={onChanged} />
              </div>
            ) : null}
          </>
        ) : null}
        {isFile && item.isPending ? <Loading /> : null}
        {!isFile ? <DeletedItems folder={path} onChanged={onChanged} /> : null}
        {emptying ? (
          <ConfirmDialog
            title={t("trash.emptyTitle")}
            description={t("trash.emptyHint")}
            action={t("trash.emptyAction")}
            run={() => artifactory.trashEmpty()}
            onClose={() => setEmptying(false)}
            onDone={() => {
              setEmptying(false);
              onChanged({ message: t("trash.emptied"), to: { repo: TRASH_REPO, path: "", folder: true } });
            }}
          />
        ) : null}
      </section>
    </ScrollArea>
  );
}
