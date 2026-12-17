/**
 * Selection steps of the create wizard (task 8.2): build runs, versions of
 * other release bundles, or artifacts (a path list or an AQL query).
 */
import { useQuery } from "@tanstack/react-query";
import { X } from "lucide-react";
import { useId, useState } from "react";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { Button } from "@indentia/ui/primitives/button";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Combobox, ComboboxContent, ComboboxEmpty, ComboboxInput, ComboboxItem, ComboboxList } from "@indentia/ui/primitives/combobox";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldDescription, FieldError, FieldLabel, FieldLegend, FieldSet } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Label } from "@indentia/ui/primitives/label";
import { RadioGroup, RadioGroupItem } from "@indentia/ui/primitives/radio-group";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { Textarea } from "@indentia/ui/primitives/textarea";
import { ApiError } from "../api";
import { builds } from "../api/builds";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { lastSegment, runRows } from "../builds/model";
import { buildRuns } from "../builds/queries";
import { useDebounced } from "../repositories/RepositoryEditorPage";
import { byLastActivity, statusVariant } from "./model";
import { bundleRecords } from "./queries";
import { useStatusLabel } from "./ReleaseBundlesPage";
import { isItemsQuery, parsePaths, runId, toggled, versionId, type ArtifactMode, type Draft, type PickedRun, type PickedVersion } from "./createModel";

type SetField = <K extends keyof Draft>(k: K, v: Draft[K]) => void;

/** The picked items, each with a Remove button. */
function Picked<T>({ items, label, id, onRemove, title }: { items: T[]; label: (t: T) => string; id: (t: T) => string; onRemove: (t: T) => void; title: string }) {
  const { t } = useI18n();
  return (
    <section aria-label={title} className="flex flex-col gap-2">
      <h3 className="text-sm font-medium">
        {title} <span className="text-muted-foreground">({items.length})</span>
      </h3>
      {items.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("bundleNew.picked.none")}</p>
      ) : (
        <ul className="flex flex-wrap gap-2">
          {items.map((it) => (
            <li key={id(it)} className="flex items-center gap-1 rounded-md border px-2 py-1 text-sm">
              <span className="tabular-nums">{label(it)}</span>
              <Button type="button" variant="ghost" size="icon" className="size-6" aria-label={t("bundleNew.picked.remove", { item: label(it) })} onClick={() => onRemove(it)}>
                <X aria-hidden="true" />
              </Button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** A table of rows with a checkbox each (and one for all of them). */
function PickTable<T>({
  caption,
  rows,
  id,
  isPicked,
  canPick = () => true,
  onPick,
  head,
  cells,
}: {
  caption: string;
  rows: T[];
  id: (t: T) => string;
  isPicked: (t: T) => boolean;
  canPick?: (t: T) => boolean;
  onPick: (items: T[], on: boolean) => void;
  head: string[];
  cells: (t: T) => React.ReactNode[];
}) {
  const { t } = useI18n();
  const pickable = rows.filter(canPick);
  const all = pickable.length > 0 && pickable.every(isPicked);
  const some = pickable.some(isPicked);
  return (
    <Table aria-label={caption}>
      <TableHeader>
        <TableRow>
          <TableHead className="w-10">
            <Checkbox
              aria-label={t("bundleNew.pick.all")}
              checked={all ? true : some ? "indeterminate" : false}
              disabled={pickable.length === 0}
              onCheckedChange={(v) => onPick(pickable, v === true)}
            />
          </TableHead>
          {head.map((h) => (
            <TableHead key={h}>{h}</TableHead>
          ))}
        </TableRow>
      </TableHeader>
      <TableBody>
        {rows.map((r) => {
          const c = cells(r);
          return (
            <TableRow key={id(r)} data-state={isPicked(r) ? "selected" : undefined}>
              <TableCell>
                <Checkbox
                  aria-label={t("bundleNew.pick.one", { item: String(c[0]) })}
                  checked={isPicked(r)}
                  disabled={!canPick(r)}
                  onCheckedChange={(v) => onPick([r], v === true)}
                />
              </TableCell>
              {c.map((cell, i) => (
                <TableCell key={i}>{cell}</TableCell>
              ))}
            </TableRow>
          );
        })}
      </TableBody>
    </Table>
  );
}

// --- Builds ---

export function BuildsSelection({ draft, set, project }: { draft: Draft; set: SetField; project?: string }) {
  const { t, locale } = useI18n();
  const id = useId();
  const list = useQuery({ queryKey: ["builds", "names", project ?? null], queryFn: ({ signal }) => builds.list(project, signal) });
  const [build, setBuild] = useState<string>(draft.runs[0]?.name ?? "");
  const runs = useQuery({ ...buildRuns(build, project), enabled: !!build });
  const names = (list.data ?? []).map((b) => lastSegment(b.uri)).filter(Boolean);
  if (build && !names.includes(build)) names.unshift(build);
  const pick = (items: PickedRun[], on: boolean) => set("runs", toggled(draft.runs, items, on, runId));

  let body;
  if (!build) body = <p className="text-sm text-muted-foreground">{t("bundleNew.builds.choose")}</p>;
  else if (runs.isPending) body = <Loading />;
  else if (runs.isError) {
    body =
      runs.error instanceof ApiError && runs.error.status === 404 ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t("bundleNew.builds.noRuns", { name: build })}</EmptyTitle>
          </EmptyHeader>
        </Empty>
      ) : (
        <ErrorState error={runs.error} onRetry={() => void runs.refetch()} />
      );
  } else {
    const rows = runRows(runs.data).map((r) => ({ ...r, name: build }));
    body = (
      <PickTable
        caption={t("bundleNew.builds.runs", { name: build })}
        rows={rows}
        id={(r) => runId(r)}
        isPicked={(r) => draft.runs.some((p) => runId(p) === runId(r))}
        onPick={(items, on) => pick(items.map(({ name, number }) => ({ name, number })), on)}
        head={[t("bundleNew.builds.col.number"), t("bundleNew.builds.col.started")]}
        cells={(r) => [r.number, formatDate(r.started, locale)]}
      />
    );
  }

  return (
    <div className="flex flex-col gap-4">
      {list.isError ? (
        <ErrorState error={list.error} onRetry={() => void list.refetch()} />
      ) : list.isSuccess && names.length === 0 ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t("bundleNew.builds.empty")}</EmptyTitle>
            <EmptyDescription>{project ? t("bundleNew.builds.empty.project", { project }) : t("bundleNew.builds.empty.hint")}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <Field>
          <FieldLabel htmlFor={`${id}-build`}>{t("bundleNew.builds.build")}</FieldLabel>
          <Combobox<string> items={names} value={build || null} onValueChange={(v: string | null) => setBuild(v ?? "")} disabled={list.isPending}>
            <ComboboxInput id={`${id}-build`} aria-label={t("bundleNew.builds.build")} placeholder={list.isPending ? t("common.loading") : t("bundleNew.builds.placeholder")} className="w-80" />
            <ComboboxContent>
              <ComboboxEmpty>{t("bundleNew.builds.none")}</ComboboxEmpty>
              <ComboboxList>
                {(item: string) => (
                  <ComboboxItem key={item} value={item}>
                    {item}
                  </ComboboxItem>
                )}
              </ComboboxList>
            </ComboboxContent>
          </Combobox>
        </Field>
      )}
      {body}
      <div className="flex items-center gap-2">
        <Checkbox id={`${id}-deps`} checked={draft.includeDependencies} onCheckedChange={(v) => set("includeDependencies", v === true)} aria-describedby={`${id}-deps-hint`} />
        <div className="flex flex-col gap-0.5">
          <Label htmlFor={`${id}-deps`}>{t("bundleNew.builds.deps")}</Label>
          <span id={`${id}-deps-hint`} className="text-xs text-muted-foreground">
            {t("bundleNew.builds.deps.hint")}
          </span>
        </div>
      </div>
      <Picked
        title={t("bundleNew.builds.picked")}
        items={draft.runs}
        id={runId}
        label={(r) => `${r.name} #${r.number}`}
        onRemove={(r) => pick([r], false)}
      />
    </div>
  );
}

// --- Release bundles ---

export function BundlesSelection({ draft, set, project }: { draft: Draft; set: SetField; project?: string }) {
  const { t, locale } = useI18n();
  const statusLabel = useStatusLabel();
  const id = useId();
  const [name, setName] = useState(draft.versions[0]?.name ?? "");
  const bundle = useDebounced(name.trim());
  const records = useQuery({ ...bundleRecords(bundle, project), enabled: !!bundle });
  const pick = (items: PickedVersion[], on: boolean) => set("versions", toggled(draft.versions, items, on, versionId));

  let body;
  if (!bundle) body = <p className="text-sm text-muted-foreground">{t("bundleNew.bundles.choose")}</p>;
  else if (records.isPending) body = <Loading />;
  else if (records.isError) {
    body =
      records.error instanceof ApiError && records.error.status === 404 ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t("bundles.notFound", { name: bundle })}</EmptyTitle>
            <EmptyDescription>{t("bundleNew.bundles.notFound.hint")}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <ErrorState error={records.error} onRetry={() => void records.refetch()} />
      );
  } else if (records.data.versions.length === 0) {
    body = <p className="text-sm text-muted-foreground">{t("bundles.versions.empty")}</p>;
  } else {
    const rows = [...records.data.versions].sort(byLastActivity);
    const asPicked = (v: (typeof rows)[number]): PickedVersion => ({ name: bundle, version: v.release_bundle_version, repository: v.repository_key });
    body = (
      <PickTable
        caption={t("bundleNew.bundles.versions", { name: bundle })}
        rows={rows}
        id={(v) => v.release_bundle_version}
        isPicked={(v) => draft.versions.some((p) => versionId(p) === versionId(asPicked(v)))}
        canPick={(v) => !v.status || v.status.toUpperCase() === "COMPLETED"}
        onPick={(items, on) => pick(items.map(asPicked), on)}
        head={[t("bundles.versions.col.version"), t("bundles.versions.col.status"), t("bundles.versions.col.createdBy"), t("bundleNew.bundles.col.created")]}
        cells={(v) => [
          v.release_bundle_version,
          v.status ? (
            <StatusBadge variant={statusVariant(v.status)} textCase="normal">
              {statusLabel(v.status)}
            </StatusBadge>
          ) : (
            ""
          ),
          v.created_by ?? "",
          formatDate(v.created, locale),
        ]}
      />
    );
  }

  return (
    <div className="flex flex-col gap-4">
      <Field>
        <FieldLabel htmlFor={`${id}-bundle`}>{t("bundleNew.bundles.bundle")}</FieldLabel>
        <Input id={`${id}-bundle`} value={name} className="w-80" autoComplete="off" onChange={(e) => setName(e.target.value)} aria-describedby={`${id}-bundle-hint`} />
        <FieldDescription id={`${id}-bundle-hint`}>{t("bundleNew.bundles.bundle.hint")}</FieldDescription>
      </Field>
      {body}
      <Picked
        title={t("bundleNew.bundles.picked")}
        items={draft.versions}
        id={versionId}
        label={(v) => `${v.name} ${v.version}`}
        onRemove={(v) => pick([v], false)}
      />
    </div>
  );
}

// --- Artifacts ---

export function ArtifactsSelection({ draft, set }: { draft: Draft; set: SetField }) {
  const { t } = useI18n();
  const id = useId();
  const { paths, invalid } = parsePaths(draft.paths);
  const aqlBad = draft.aql.trim() !== "" && !isItemsQuery(draft.aql);
  return (
    <div className="flex flex-col gap-4">
      <FieldSet>
        <FieldLegend variant="label">{t("bundleNew.artifacts.mode")}</FieldLegend>
        <RadioGroup value={draft.artifactMode} onValueChange={(v) => set("artifactMode", v as ArtifactMode)} aria-label={t("bundleNew.artifacts.mode")}>
          {(["paths", "aql"] as const).map((m) => (
            <div key={m} className="flex items-center gap-2">
              <RadioGroupItem id={`${id}-mode-${m}`} value={m} />
              <Label htmlFor={`${id}-mode-${m}`}>{t(m === "paths" ? "bundleNew.artifacts.mode.paths" : "bundleNew.artifacts.mode.aql")}</Label>
            </div>
          ))}
        </RadioGroup>
      </FieldSet>
      {draft.artifactMode === "paths" ? (
        <Field data-invalid={invalid.length > 0}>
          <FieldLabel htmlFor={`${id}-paths`}>{t("bundleNew.artifacts.paths")}</FieldLabel>
          <Textarea
            id={`${id}-paths`}
            rows={6}
            className="font-mono text-xs"
            value={draft.paths}
            placeholder="libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar"
            aria-invalid={invalid.length > 0 || undefined}
            aria-describedby={`${id}-paths-hint`}
            onChange={(e) => set("paths", e.target.value)}
          />
          {invalid.length > 0 ? (
            <FieldError id={`${id}-paths-hint`}>{t("bundleNew.artifacts.paths.invalid", { lines: invalid.join(", ") })}</FieldError>
          ) : (
            <FieldDescription id={`${id}-paths-hint`}>{t("bundleNew.artifacts.paths.hint", { count: paths.length })}</FieldDescription>
          )}
        </Field>
      ) : (
        <Field data-invalid={aqlBad}>
          <FieldLabel htmlFor={`${id}-aql`}>{t("bundleNew.artifacts.aql")}</FieldLabel>
          <Textarea
            id={`${id}-aql`}
            rows={6}
            className="font-mono text-xs"
            value={draft.aql}
            placeholder={'items.find({"repo": "libs-release-local", "path": {"$match": "org/acme/demo/1.2.0"}})'}
            aria-invalid={aqlBad || undefined}
            aria-describedby={`${id}-aql-hint`}
            onChange={(e) => set("aql", e.target.value)}
          />
          {aqlBad ? <FieldError id={`${id}-aql-hint`}>{t("bundleNew.artifacts.aql.invalid")}</FieldError> : <FieldDescription id={`${id}-aql-hint`}>{t("bundleNew.artifacts.aql.hint")}</FieldDescription>}
        </Field>
      )}
    </div>
  );
}
