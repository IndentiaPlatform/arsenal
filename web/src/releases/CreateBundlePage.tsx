/**
 * `/release-bundles/new` (task 8.2): wizard that creates a release bundle
 * version. **Details** (name, version, optional signing key, the header
 * project, source) → **Builds** / **Release bundles** / **Artifacts**
 * selection → **Contents** review → Create. `?source=` picks the source,
 * `?name=` a new version of an existing bundle, `?build=&numbers=` runs
 * picked on the builds pages.
 */
import { useMutation, useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft } from "lucide-react";
import { useState, type ReactNode } from "react";
import { Link, useNavigate, useSearchParams } from "react-router";
import { MetadataPanel, TreeTable, type TreeTableNode } from "@indentia/ui/ops/data";
import { FormSectionCard, FormWizard, type FormWizardStep } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Field, FieldDescription, FieldError, FieldLabel, FieldLegend, FieldSet } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { RadioGroup, RadioGroupItem } from "@indentia/ui/primitives/radio-group";
import { ApiError, keyPairs, lifecycle } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { buildRun } from "../builds/queries";
import { useDebounced, useLabelled } from "../repositories/RepositoryEditorPage";
import { messageOf } from "../users/UserSheet";
import {
  createBody,
  isCreateSource,
  NAME_MAX,
  nameProblem,
  parsePaths,
  runId,
  runModules,
  runsFromQuery,
  selectionReady,
  versionId,
  VERSION_MAX,
  type Draft,
} from "./createModel";
import { ArtifactsSelection, BuildsSelection, BundlesSelection } from "./CreateSelection";
import { bundlePath, CREATE_SOURCES, type CreateSource } from "./model";
import { bundleKeys, bundleRecords } from "./queries";

/** Where the bundle page tells the user a version was just created. */
export type CreatedState = { createdVersion?: string };

export function CreateBundlePage() {
  const [params] = useSearchParams();
  // A fresh wizard when the entry point changes (another bundle or run selection); switching the source keeps the draft.
  return <CreateBundleWizard key={["name", "build", "numbers", "project"].map((k) => params.get(k) ?? "").join("\u0000")} />;
}

function CreateBundleWizard() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const client = useQueryClient();
  const [project] = useProjectScope();
  const [params, setParams] = useSearchParams();
  const fixedName = params.get("name")?.trim() ?? "";
  const source: CreateSource = isCreateSource(params.get("source")) ? (params.get("source") as CreateSource) : "builds";
  const [draft, setDraft] = useState<Draft>(() => ({
    name: fixedName,
    version: "",
    source,
    runs: runsFromQuery(params.get("build"), params.get("numbers")),
    includeDependencies: false,
    versions: [],
    artifactMode: "paths",
    paths: "",
    aql: "",
  }));
  const [signingKey, setSigningKey] = useState("");
  const [step, setStep] = useState(0);
  // A required field says so once the user has left it empty.
  const [left, setLeft] = useState({ name: false, version: false });
  const set = <K extends keyof Draft>(k: K, v: Draft[K]) => setDraft((d) => ({ ...d, [k]: v }));
  const wizard = useLabelled('nav[aria-label="Wizard steps"]', t("bundleNew.steps"));

  const keys = useQuery({ queryKey: ["security", "keypairs"], queryFn: ({ signal }) => keyPairs.list(signal) });

  // Version check against the bundle's existing versions (a 404 means a new bundle).
  const nameNow = draft.name.trim();
  const debouncedName = useDebounced(nameNow);
  const namePb = nameProblem(draft.name, NAME_MAX);
  const existing = useQuery({ ...bundleRecords(debouncedName, project), enabled: !!debouncedName && !nameProblem(debouncedName, NAME_MAX) });
  const versionPb = nameProblem(draft.version, VERSION_MAX);
  let versionState: "ok" | "checking" | "taken" | "unknown" = "ok";
  if (!versionPb && !namePb) {
    if (debouncedName !== nameNow || existing.isPending) versionState = "checking";
    else if (existing.isError) versionState = existing.error instanceof ApiError && existing.error.status === 404 ? "ok" : "unknown";
    else if (existing.data.versions.some((v) => v.release_bundle_version === draft.version.trim())) versionState = "taken";
  }
  const detailsValid = !namePb && !versionPb && versionState !== "taken" && versionState !== "checking";
  const selectionValid = selectionReady(draft);

  const create = useMutation({
    mutationFn: () => lifecycle.createBundle(createBody(draft, project), { project, signingKey: signingKey || undefined }),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: bundleKeys.all });
      const state: CreatedState = { createdVersion: draft.version.trim() };
      navigate(withScope(bundlePath(draft.name.trim()), project), { state });
    },
  });

  const changeSource = (s: CreateSource) => {
    set("source", s);
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        p.set("source", s);
        return p;
      },
      { replace: true },
    );
  };

  const problemText = (pb: string | undefined, max: number) =>
    pb === "required" ? t("bundleNew.problem.required") : pb === "length" ? t("bundleNew.problem.length", { max }) : pb === "chars" ? t("bundleNew.problem.chars") : undefined;
  const nameError = left.name || nameNow ? problemText(namePb, NAME_MAX) : undefined;
  const versionError =
    (left.version || draft.version.trim() ? problemText(versionPb, VERSION_MAX) : undefined) ??
    (versionState === "taken" ? t("bundleNew.version.taken", { version: draft.version.trim(), name: nameNow }) : undefined);
  const versionHint =
    versionState === "checking" ? t("bundleNew.version.checking") : versionState === "unknown" ? t("bundleNew.version.unknown") : t("bundleNew.version.hint", { max: VERSION_MAX });

  const selectionTitle = t(`bundleNew.step.${draft.source}` as MessageKey);
  const keyList = keys.data ?? [];

  const details = (
    <FormSectionCard title={t("bundleNew.section.details")}>
      <div className="flex flex-col gap-4">
        <Field data-invalid={!!nameError}>
          <FieldLabel htmlFor="bundle-name">{t("bundleNew.name")}</FieldLabel>
          <Input
            id="bundle-name"
            value={draft.name}
            autoComplete="off"
            readOnly={!!fixedName}
            aria-invalid={nameError ? true : undefined}
            aria-describedby="bundle-name-hint"
            onBlur={() => setLeft((l) => ({ ...l, name: true }))}
            onChange={(e) => set("name", e.target.value)}
          />
          {nameError ? (
            <FieldError id="bundle-name-hint">{nameError}</FieldError>
          ) : (
            <FieldDescription id="bundle-name-hint">{fixedName ? t("bundleNew.name.fixed") : t("bundleNew.name.hint", { max: NAME_MAX })}</FieldDescription>
          )}
        </Field>
        <Field data-invalid={!!versionError}>
          <FieldLabel htmlFor="bundle-version">{t("bundleNew.version")}</FieldLabel>
          <Input
            id="bundle-version"
            value={draft.version}
            autoComplete="off"
            aria-invalid={versionError ? true : undefined}
            aria-describedby="bundle-version-hint"
            onBlur={() => setLeft((l) => ({ ...l, version: true }))}
            onChange={(e) => set("version", e.target.value)}
          />
          {versionError ? (
            <FieldError id="bundle-version-hint">{versionError}</FieldError>
          ) : (
            <FieldDescription id="bundle-version-hint" aria-live="polite">
              {versionHint}
            </FieldDescription>
          )}
        </Field>
        <Field>
          <FieldLabel htmlFor="bundle-key">{t("bundleNew.key")}</FieldLabel>
          <NativeSelect id="bundle-key" value={signingKey} className="w-80" disabled={keys.isPending} aria-describedby="bundle-key-hint" onChange={(e) => setSigningKey(e.target.value)}>
            <NativeSelectOption value="">{keys.isPending ? t("common.loading") : t("bundleNew.key.default")}</NativeSelectOption>
            {keyList.map((k) => (
              <NativeSelectOption key={k.pairName} value={k.pairName}>
                {k.pairType ? `${k.pairName} (${k.pairType})` : k.pairName}
              </NativeSelectOption>
            ))}
          </NativeSelect>
          {keys.isError ? (
            <FieldError id="bundle-key-hint">
              {t("bundleNew.key.error")}{" "}
              <Button type="button" variant="link" size="sm" className="h-auto p-0" onClick={() => void keys.refetch()}>
                {t("common.retry")}
              </Button>
            </FieldError>
          ) : (
            <FieldDescription id="bundle-key-hint">{keys.isSuccess && keyList.length === 0 ? t("bundleNew.key.none") : t("bundleNew.key.hint")}</FieldDescription>
          )}
        </Field>
        <Field>
          <FieldLabel htmlFor="bundle-project">{t("bundleNew.project")}</FieldLabel>
          <Input id="bundle-project" value={project ?? t("bundleNew.project.default")} readOnly className="w-80" aria-describedby="bundle-project-hint" />
          <FieldDescription id="bundle-project-hint">{t("bundleNew.project.hint")}</FieldDescription>
        </Field>
        <FieldSet>
          <FieldLegend variant="label">{t("bundleNew.source")}</FieldLegend>
          <RadioGroup value={draft.source} onValueChange={(v) => isCreateSource(v) && changeSource(v)} aria-label={t("bundleNew.source")}>
            {CREATE_SOURCES.map((s) => (
              <div key={s} className="flex items-center gap-2">
                <RadioGroupItem id={`bundle-source-${s}`} value={s} />
                <Label htmlFor={`bundle-source-${s}`}>{t(`bundles.create.${s}` as MessageKey)}</Label>
              </div>
            ))}
          </RadioGroup>
        </FieldSet>
      </div>
    </FormSectionCard>
  );

  let selection: ReactNode;
  if (draft.source === "builds") selection = <BuildsSelection draft={draft} set={set} project={project} />;
  else if (draft.source === "release_bundles") selection = <BundlesSelection draft={draft} set={set} project={project} />;
  else selection = <ArtifactsSelection draft={draft} set={set} />;

  const steps: FormWizardStep[] = [
    { id: "details", title: t("bundleNew.step.details"), description: t("bundleNew.step.details.hint"), valid: detailsValid, content: details },
    {
      id: "selection",
      title: selectionTitle,
      description: t("bundleNew.step.selection.hint"),
      valid: selectionValid,
      content: <FormSectionCard title={selectionTitle}>{selection}</FormSectionCard>,
    },
    {
      id: "contents",
      title: t("bundleNew.step.contents"),
      description: t("bundleNew.step.contents.hint"),
      valid: !create.isPending,
      content: (
        <div className="flex flex-col gap-4">
          <MetadataPanel
            sections={[
              {
                id: "summary",
                title: t("bundleNew.summary"),
                fields: [
                  { label: t("bundleNew.name"), value: nameNow },
                  { label: t("bundleNew.version"), value: draft.version.trim() },
                  { label: t("bundleNew.key"), value: signingKey || t("bundleNew.key.default") },
                  { label: t("bundleNew.project"), value: project ?? t("bundleNew.project.default") },
                  { label: t("bundleNew.source"), value: t(`bundles.create.${draft.source}` as MessageKey) },
                ],
              },
            ]}
          />
          <FormSectionCard title={t("bundleNew.contents")}>
            <Contents draft={draft} project={project} />
          </FormSectionCard>
          {create.isPending ? (
            <p role="status" className="text-sm text-muted-foreground">
              {t("bundleNew.creating")}
            </p>
          ) : null}
          {create.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertTitle>{t("bundleNew.failed")}</AlertTitle>
              <AlertDescription>{messageOf(create.error)}</AlertDescription>
            </Alert>
          ) : null}
        </div>
      ),
    },
  ];
  const canReach = (i: number) => steps.slice(0, i).every((s) => s.valid !== false);

  return (
    <section className="flex flex-col gap-4">
      <Link
        to={withScope(fixedName ? bundlePath(fixedName) : "/release-bundles", project)}
        className="inline-flex w-fit items-center gap-1 text-sm text-muted-foreground underline-offset-4 hover:underline"
      >
        <ArrowLeft aria-hidden="true" className="size-4" />
        {fixedName ? t("bundleNew.backTo", { name: fixedName }) : t("bundles.back")}
      </Link>
      <PageHeading title={fixedName ? t("bundleNew.title.version", { name: fixedName }) : t("bundleNew.title")} description={t("bundleNew.description")} />
      <div ref={wizard}>
        <FormWizard
          steps={steps}
          currentStep={step}
          onStepChange={(i) => {
            if (i <= step || canReach(i)) setStep(i);
          }}
          onComplete={() => !create.isPending && create.mutate()}
          continueLabel={t("bundleNew.continue")}
          backLabel={t("bundleNew.backStep")}
          completeLabel={t("bundleNew.create")}
        />
      </div>
    </section>
  );
}

/** Every node with children, so the review opens fully expanded. */
const branchIds = (nodes: TreeTableNode[]): string[] => nodes.flatMap((n) => (n.children?.length ? [n.id, ...branchIds(n.children)] : []));

/** The contents review: runs with their modules and files, bundle versions, or artifact paths by repository. */
function Contents({ draft, project }: { draft: Draft; project?: string }) {
  const { t } = useI18n();
  const runs = useQueries({ queries: draft.source === "builds" ? draft.runs.map((r) => buildRun(r.name, r.number, project)) : [] });
  const columns = [
    { id: "item", label: t("bundleNew.contents.col.item") },
    { id: "kind", label: t("bundleNew.contents.col.kind"), width: "10rem" },
  ];
  let nodes: TreeTableNode[] = [];
  let failed: { label: string; error: unknown; retry: () => void }[] = [];

  if (draft.source === "builds") {
    nodes = draft.runs.map((r, i) => {
      const q = runs[i];
      const status = q?.isPending ? { label: t("common.loading") } : q?.isError ? { label: t("bundles.unavailable"), tone: "red" as const } : undefined;
      const modules = q?.isSuccess ? runModules(q.data, draft.includeDependencies) : [];
      return {
        id: runId(r),
        cells: [`${r.name} #${r.number}`, t("bundleNew.contents.kind.run")],
        status,
        children: modules.map((m) => ({
          id: `${runId(r)}\u0000${m.id}`,
          cells: [m.id, t("bundleNew.contents.kind.module")],
          children: [
            ...m.artifacts.map((a, j) => ({ id: `${runId(r)}\u0000${m.id}\u0000a${j}`, cells: [a, t("bundleNew.contents.kind.artifact")] })),
            ...m.dependencies.map((d, j) => ({ id: `${runId(r)}\u0000${m.id}\u0000d${j}`, cells: [d, t("bundleNew.contents.kind.dependency")] })),
          ],
        })),
      };
    });
    failed = draft.runs.flatMap((r, i) => (runs[i]?.isError ? [{ label: `${r.name} #${r.number}`, error: runs[i].error, retry: () => void runs[i].refetch() }] : []));
  } else if (draft.source === "release_bundles") {
    nodes = [...new Set(draft.versions.map((v) => v.name))].map((name) => ({
      id: name,
      cells: [name, t("bundleNew.contents.kind.bundle")],
      children: draft.versions
        .filter((v) => v.name === name)
        .map((v) => ({ id: versionId(v), cells: [v.version, t("bundleNew.contents.kind.version")] })),
    }));
  } else if (draft.artifactMode === "paths") {
    const paths = parsePaths(draft.paths).paths;
    nodes = [...new Set(paths.map((p) => p.split("/")[0]))].map((repo) => ({
      id: repo,
      cells: [repo, t("bundleNew.contents.kind.repository")],
      children: paths.filter((p) => p.split("/")[0] === repo).map((p) => ({ id: p, cells: [p.slice(repo.length + 1), t("bundleNew.contents.kind.artifact")] })),
    }));
  } else {
    return (
      <div className="flex flex-col gap-2">
        <p className="text-sm text-muted-foreground">{t("bundleNew.contents.aql")}</p>
        <pre className="overflow-auto rounded-md border bg-muted/40 p-3 font-mono text-xs" aria-label={t("bundleNew.artifacts.aql")}>
          {draft.aql.trim()}
        </pre>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-3">
      {failed.map((f) => (
        <p key={f.label} role="alert" className="text-sm text-muted-foreground">
          {t("bundleNew.contents.runError", { run: f.label, message: messageOf(f.error) })}{" "}
          <Button type="button" variant="link" size="sm" className="h-auto p-0" onClick={f.retry}>
            {t("common.retry")}
          </Button>
        </p>
      ))}
      {/* TreeTable reads its expanded rows once; remount it when loaded runs add modules. */}
      <TreeTable key={branchIds(nodes).join("\u0001")} columns={columns} nodes={nodes} defaultExpandedIds={branchIds(nodes)} statusHeader={t("bundleNew.contents.col.status")} />
    </div>
  );
}
