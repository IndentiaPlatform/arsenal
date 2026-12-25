/**
 * Create and edit local, remote (task 3.2) and virtual (task 3.3) repositories.
 *
 * - `/admin/repositories/new/:class`: wizard — package type, Basic, Advanced —
 *   then `PUT /artifactory/api/repositories/{key}`; the key is checked live
 *   with `GET …/repositories/existence`.
 * - `/admin/repositories/:class/:key/edit`: tabs Basic, Advanced,
 *   Replications (task 3.7) and Multi-site (task 3.5, locals), kept in
 *   `?tab=`; federated repositories have Basic, Federation and Advanced and
 *   open on Federation (`FederationFields.tsx`); Save sends only the changed fields with `POST …/repositories/{key}`.
 *   Remotes test their URL (`POST …/system/verifyconnection`); locals of a
 *   package type with an index can be reindexed. Virtuals get an ordered
 *   member list and a deployment target (`VirtualFields.tsx`) and only the
 *   Basic and Advanced tabs.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, Globe, HardDrive, Network, PackageOpen, Plug, RefreshCw, Settings2, ShieldCheck, Timer } from "lucide-react";
import { createElement, useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { Link, useLocation, useNavigate, useParams, useSearchParams } from "react-router";
import { FormSectionCard, FormWizard, OptionCardGroup } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { ApiError, artifactory, queries, type RepoClass, type RepositoryConfig } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { packageIcon } from "../artifacts/adapter";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import {
  advancedInvalid,
  basicInvalid,
  configDiff,
  createBody,
  defaultTab,
  fieldProblems,
  isEditable,
  isMavenLike,
  isStored,
  keyProblem,
  LAYOUTS,
  newConfig,
  PACKAGE_TYPES,
  packageLabel,
  reindexPath,
  REMOTE_NUMBERS,
  tabsFor,
  withDefaults,
  type EditorTab,
  type FieldProblems,
  type NumberField,
} from "./editorModel";
import { numberValue, Sections, SwitchField, TextField, type Setter } from "./fields";
import { FederationTab, MultiSiteTab } from "./FederationFields";
import { editUrl, recordRecentRepo } from "./model";
import { RegistryPolicyCard } from "./RegistryPolicy";
import { ReplicationsTab } from "./ReplicationsTab";
import { DockerRouting } from "./DockerRouting";
import { useVirtualMembers, VirtualAdvancedFields, VirtualBasicFields, type VirtualMembersData } from "./VirtualFields";

const CLASS_KEYS: Record<RepoClass, MessageKey> = {
  local: "repos.view.local",
  remote: "repos.view.remote",
  virtual: "repos.view.virtual",
  federated: "repos.view.federated",
};

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Give a library landmark or group our localised name (the library has no prop for it, see UI-GAPS 3.2). */
export function useLabelled(selector: string, label: string) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.querySelector(selector)?.setAttribute("aria-label", label);
  });
  return ref;
}

export function useDebounced<T>(value: T, ms = 300): T {
  const [v, setV] = useState(value);
  useEffect(() => {
    const id = setTimeout(() => setV(value), ms);
    return () => clearTimeout(id);
  }, [value, ms]);
  return v;
}

type KeyStatus = "required" | "chars" | "length" | "cacheSuffix" | "checking" | "free" | "taken" | "unknown";

/** Format rules first, then `GET …/repositories/existence` (debounced). */
function useKeyStatus(key: string, rclass: RepoClass): KeyStatus {
  const trimmed = key.trim();
  const problem = keyProblem(trimmed, rclass);
  const debounced = useDebounced(trimmed);
  const exists = useQuery({
    queryKey: ["repositories", "existence", debounced],
    queryFn: ({ signal }) => artifactory.repositoryExists(debounced, signal),
    enabled: !problem && debounced === trimmed,
    retry: false,
    staleTime: 0,
  });
  if (problem) return problem;
  if (debounced !== trimmed || exists.isPending) return "checking";
  if (exists.isError) return "unknown";
  return exists.data?.exists ? "taken" : "free";
}

// --- Basic ---

function KeyField({ id, value, onChange, status }: { id: string; value: string; onChange: (v: string) => void; status: KeyStatus }) {
  const { t } = useI18n();
  const bad = status === "taken" || status === "required" || status === "chars" || status === "length" || status === "cacheSuffix";
  // "Required" is shown only once something was typed; an untouched key is just empty.
  const showError = bad && !(status === "required" && value === "");
  const note: Record<KeyStatus, MessageKey> = {
    required: "repoEdit.key.required",
    chars: "repoEdit.key.chars",
    length: "repoEdit.key.length",
    cacheSuffix: "repoEdit.key.cacheSuffix",
    checking: "repoEdit.key.checking",
    free: "repoEdit.key.free",
    taken: "repoEdit.key.taken",
    unknown: "repoEdit.key.unknown",
  };
  return (
    <Field data-invalid={showError}>
      <FieldLabel htmlFor={id}>{t("repoEdit.field.key")}</FieldLabel>
      <Input
        id={id}
        value={value}
        required
        autoComplete="off"
        spellCheck={false}
        aria-invalid={showError || undefined}
        aria-describedby={`${id}-hint ${id}-status`}
        onChange={(e) => onChange(e.target.value)}
      />
      <FieldDescription id={`${id}-hint`}>{t("repoEdit.field.key.hint")}</FieldDescription>
      {showError ? (
        <FieldError id={`${id}-status`}>{t(note[status])}</FieldError>
      ) : (
        <p id={`${id}-status`} role="status" className="text-xs text-muted-foreground">
          {value === "" ? "" : t(note[status])}
        </p>
      )}
    </Field>
  );
}

function BasicFields({
  draft,
  set,
  problems,
  keyField,
  editing,
  members,
}: {
  draft: RepositoryConfig;
  set: Setter;
  problems: FieldProblems;
  keyField?: ReactNode;
  editing: boolean;
  members: VirtualMembersData;
}) {
  const { t } = useI18n();
  const id = useId();
  const remote = draft.rclass === "remote";
  const cargo = draft.packageType.toLowerCase() === "cargo";
  const str = (k: string) => String(draft[k] ?? "");
  const urlError = problems.url === "required" ? t("repoEdit.url.required") : problems.url ? t("repoEdit.url.invalid") : undefined;
  return (
    <Sections>
      <FormSectionCard icon={Settings2} title={t("repoEdit.section.general")}>
        <div className="grid gap-4 md:grid-cols-2">
          {keyField}
          <Field>
            <FieldLabel htmlFor={`${id}-layout`}>{t("repoEdit.field.layout")}</FieldLabel>
            <NativeSelect id={`${id}-layout`} value={str("repoLayoutRef")} onChange={(e) => set({ repoLayoutRef: e.target.value })}>
              {[...new Set([str("repoLayoutRef"), ...LAYOUTS])].filter(Boolean).map((l) => (
                <NativeSelectOption key={l} value={l}>
                  {l}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Field>
          <TextField id={`${id}-desc`} label={t("repoEdit.field.description")} value={str("description")} onChange={(v) => set({ description: v })} />
          <TextField id={`${id}-notes`} label={t("repoEdit.field.notes")} value={str("notes")} onChange={(v) => set({ notes: v })} multiline />
        </div>
      </FormSectionCard>
      {remote ? (
        <RemoteFields draft={draft} set={set} urlError={urlError} editing={editing} />
      ) : null}
      {draft.rclass === "virtual" ? <VirtualBasicFields draft={draft} set={set} problems={problems} data={members} /> : null}
      {cargo && draft.rclass !== "virtual" ? (
        <FormSectionCard icon={PackageOpen} title={t("repoEdit.section.cargo")}>
          <div className="flex flex-col gap-3">
            {remote ? (
              <TextField
                id={`${id}-registry`}
                label={t("repoEdit.field.registryUrl")}
                value={str("gitRegistryUrl")}
                onChange={(v) => set({ gitRegistryUrl: v })}
                hint={t("repoEdit.field.registryUrl.hint")}
                error={problems.gitRegistryUrl ? t("repoEdit.url.invalid") : undefined}
                type="url"
              />
            ) : null}
            <SwitchField
              id={`${id}-sparse`}
              label={t("repoEdit.field.sparseIndex")}
              hint={t("repoEdit.field.sparseIndex.hint")}
              checked={Boolean(draft.cargoInternalIndex)}
              onChange={(v) => set({ cargoInternalIndex: v })}
            />
          </div>
        </FormSectionCard>
      ) : null}
      <FormSectionCard icon={Network} title={t("repoEdit.section.patterns")} description={t("repoEdit.section.patterns.hint")}>
        <div className="grid gap-4 md:grid-cols-2">
          <TextField id={`${id}-inc`} label={t("repoEdit.field.includes")} value={str("includesPattern")} onChange={(v) => set({ includesPattern: v })} multiline />
          <TextField id={`${id}-exc`} label={t("repoEdit.field.excludes")} value={str("excludesPattern")} onChange={(v) => set({ excludesPattern: v })} multiline />
        </div>
      </FormSectionCard>
    </Sections>
  );
}

function RemoteFields({ draft, set, urlError, editing }: { draft: RepositoryConfig; set: Setter; urlError?: string; editing: boolean }) {
  const { t } = useI18n();
  const id = useId();
  const str = (k: string) => String(draft[k] ?? "");
  const test = useMutation({
    mutationFn: () =>
      artifactory.verifyConnection({
        endpoint: str("url").trim(),
        username: str("username") || undefined,
        password: str("password") || undefined,
      }),
  });
  // A new URL or credentials make an earlier result stale.
  const { reset } = test;
  const url = str("url");
  const user = str("username");
  const pass = str("password");
  useEffect(() => reset(), [url, user, pass, reset]);
  return (
    <FormSectionCard icon={Globe} title={t("repoEdit.section.remote")}>
      <div className="grid gap-4 md:grid-cols-2">
        <div className="md:col-span-2">
          <TextField id={`${id}-url`} label={t("repoEdit.field.url")} value={str("url")} onChange={(v) => set({ url: v })} error={urlError} type="url" />
        </div>
        <TextField id={`${id}-user`} label={t("repoEdit.field.username")} value={str("username")} onChange={(v) => set({ username: v })} autoComplete="off" />
        <TextField
          id={`${id}-pass`}
          label={t("repoEdit.field.password")}
          value={str("password")}
          onChange={(v) => set({ password: v })}
          type="password"
          autoComplete="new-password"
          hint={editing ? t("repoEdit.field.password.keep") : undefined}
        />
        {/* The connection test, only on a server that routes it. */}
        {served("POST /artifactory/api/system/verifyconnection") ? (
          <>
            <div className="flex flex-wrap items-center gap-3 md:col-span-2">
              <Button type="button" variant="outline" size="sm" disabled={!!urlError || test.isPending} onClick={() => test.mutate()}>
                <Plug aria-hidden="true" />
                {t("repoEdit.test")}
              </Button>
              <span role="status" className="text-sm">
                {test.isPending ? (
                  <span className="text-muted-foreground">{t("repoEdit.testing")}</span>
                ) : test.isSuccess ? (
                  <span className="text-primary">{t("repoEdit.test.ok")}</span>
                ) : null}
              </span>
            </div>
            {test.isError ? (
              <Alert variant="destructive" role="alert" className="md:col-span-2">
                <AlertDescription>{t("repoEdit.test.failed", { message: message(test.error) })}</AlertDescription>
              </Alert>
            ) : null}
          </>
        ) : null}
        <TextField id={`${id}-proxy`} label={t("repoEdit.field.proxy")} value={str("proxy")} onChange={(v) => set({ proxy: v })} hint={t("repoEdit.field.proxy.hint")} />
        <SwitchField
          id={`${id}-offline`}
          label={t("repoEdit.field.offline")}
          hint={t("repoEdit.field.offline.hint")}
          checked={Boolean(draft.offline)}
          onChange={(v) => set({ offline: v })}
        />
      </div>
    </FormSectionCard>
  );
}

// --- Advanced ---

function AdvancedFields({ draft, set, problems }: { draft: RepositoryConfig; set: Setter; problems: FieldProblems }) {
  if (draft.rclass === "virtual") return <VirtualAdvancedFields draft={draft} set={set} problems={problems} />;
  return <StoredAdvancedFields draft={draft} set={set} problems={problems} />;
}

/** Advanced settings of a local or remote repository. */
function StoredAdvancedFields({ draft, set, problems }: { draft: RepositoryConfig; set: Setter; problems: FieldProblems }) {
  const { t } = useI18n();
  const id = useId();
  const remote = draft.rclass === "remote";
  const maven = isMavenLike(draft.packageType);
  const sw = (k: string, label: MessageKey, hint?: MessageKey) => (
    <SwitchField
      key={k}
      id={`${id}-${k}`}
      label={t(label)}
      hint={hint ? t(hint) : undefined}
      checked={Boolean(draft[k])}
      onChange={(v) => set({ [k]: v })}
    />
  );
  const num = (k: NumberField, hint?: MessageKey) => (
    <TextField
      key={k}
      id={`${id}-${k}`}
      label={t(`repoEdit.field.${k}` as MessageKey)}
      value={String(draft[k] ?? "")}
      onChange={(v) => set({ [k]: numberValue(v) })}
      hint={hint ? t(hint) : undefined}
      error={problems[k] ? t("repoEdit.number.invalid") : undefined}
      type="text"
    />
  );
  return (
    <Sections>
      {maven ? (
        <FormSectionCard icon={PackageOpen} title={t("repoEdit.section.maven")}>
          <div className="flex flex-col gap-2">
            {sw("handleReleases", "repoEdit.field.handleReleases")}
            {sw("handleSnapshots", "repoEdit.field.handleSnapshots")}
            {remote ? null : <div className="max-w-xs">{num("maxUniqueSnapshots", "repoEdit.field.maxUniqueSnapshots.hint")}</div>}
          </div>
        </FormSectionCard>
      ) : null}
      <FormSectionCard icon={ShieldCheck} title={t("repoEdit.section.downloads")}>
        <div className="flex flex-col gap-2">
          {sw("xrayIndex", "repoEdit.field.xrayIndex")}
          {sw("downloadRedirect", "repoEdit.field.downloadRedirect", "repoEdit.field.downloadRedirect.hint")}
          {sw("cdnRedirect", "repoEdit.field.cdnRedirect", "repoEdit.field.cdnRedirect.hint")}
          {remote ? sw("blockMismatchingMimeTypes", "repoEdit.field.blockMime", "repoEdit.field.blockMime.hint") : null}
        </div>
      </FormSectionCard>
      {remote ? (
        <FormSectionCard icon={Timer} title={t("repoEdit.section.cache")}>
          <div className="flex flex-col gap-3">
            {sw("storeArtifactsLocally", "repoEdit.field.storeLocally")}
            {sw("hardFail", "repoEdit.field.hardFail", "repoEdit.field.hardFail.hint")}
            <div className="grid gap-4 md:grid-cols-2">{REMOTE_NUMBERS.map((k) => num(k))}</div>
          </div>
        </FormSectionCard>
      ) : null}
      <FormSectionCard icon={HardDrive} title={t("repoEdit.section.status")}>
        {sw("blackedOut", "repoEdit.field.blackedOut", "repoEdit.field.blackedOut.hint")}
      </FormSectionCard>
    </Sections>
  );
}

export function BackLink() {
  const { t } = useI18n();
  const [project] = useProjectScope();
  return (
    <Button asChild variant="ghost" size="sm">
      <Link to={withScope("/admin/repositories", project)}>
        <ArrowLeft aria-hidden="true" />
        {t("repoEdit.back")}
      </Link>
    </Button>
  );
}

function OtherClass({ rclass }: { rclass: string }) {
  const { t } = useI18n();
  return (
    <Empty className="border">
      <EmptyHeader>
        <EmptyTitle>{t("repoEdit.otherClass.title")}</EmptyTitle>
        <EmptyDescription>
          {t("repoEdit.otherClass.description", { class: CLASS_KEYS[rclass as RepoClass] ? t(CLASS_KEYS[rclass as RepoClass]) : rclass })}
        </EmptyDescription>
      </EmptyHeader>
      <EmptyContent>
        <BackLink />
      </EmptyContent>
    </Empty>
  );
}

// --- Create ---

export function RepositoryCreatePage() {
  const { t } = useI18n();
  const { class: cls } = useParams();
  const navigate = useNavigate();
  const client = useQueryClient();
  const [project] = useProjectScope();
  const [step, setStep] = useState(0);
  const [draft, setDraft] = useState<RepositoryConfig | undefined>();
  const id = useId();
  const rclass: RepoClass = isEditable(cls) ? cls : "local";
  const keyStatus = useKeyStatus(draft?.key ?? "", rclass);
  const members = useVirtualMembers(draft);
  const wizard = useLabelled('nav[aria-label="Wizard steps"]', t("repoEdit.steps"));
  const typeGroup = useLabelled('[role="radiogroup"]', t("repoEdit.step.type"));

  const create = useMutation({
    mutationFn: (body: RepositoryConfig) => artifactory.createRepository(body),
    onSuccess: async (_r, body) => {
      recordRecentRepo(body.key);
      await client.invalidateQueries({ queryKey: ["repositories"] });
      navigate(withScope(editUrl({ key: body.key, rclass }), project), { state: { created: body.key } });
    },
  });

  if (!isEditable(cls)) {
    return (
      <section className="flex flex-col gap-4">
        <PageHeading title={t("repos.new")} />
        <OtherClass rclass={cls ?? ""} />
      </section>
    );
  }

  const set: Setter = (patch) => setDraft((d) => (d ? { ...d, ...patch } : d));
  const problems: FieldProblems = draft ? { ...fieldProblems(draft), repositories: members.problem } : {};
  const keyOk = keyStatus === "free" || keyStatus === "unknown";
  const valid = [Boolean(draft), Boolean(draft) && keyOk && !basicInvalid(problems), Boolean(draft) && !advancedInvalid(problems)];
  const canReach = (i: number) => valid.slice(0, i).every(Boolean);

  const steps = [
    {
      id: "type",
      title: t("repoEdit.step.type"),
      description: t("repoEdit.step.type.hint"),
      valid: valid[0],
      content: (
        <div ref={typeGroup}>
          <OptionCardGroup
            className="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-4"
            options={PACKAGE_TYPES.map((p) => ({ id: p.id, title: p.label, icon: packageIcon(p.id), control: "radio" as const }))}
            selectedId={draft?.packageType}
            onSelect={(type) =>
              setDraft((d) => {
                if (d?.packageType === type) return d;
                // A new type gets that type's defaults; what was typed in the shared fields is kept.
                const next = newConfig(rclass, type);
                return d ? { ...next, key: d.key, description: d.description, notes: d.notes, url: rclass === "remote" ? d.url : undefined } : next;
              })
            }
          />
        </div>
      ),
    },
    {
      id: "basic",
      title: t("repoEdit.step.basic"),
      valid: valid[1],
      content: draft ? (
        <BasicFields
          draft={draft}
          set={set}
          problems={problems}
          editing={false}
          members={members}
          keyField={<KeyField id={`${id}-key`} value={draft.key} onChange={(key) => set({ key })} status={keyStatus} />}
        />
      ) : null,
    },
    {
      id: "advanced",
      title: t("repoEdit.step.advanced"),
      valid: valid[2] && !create.isPending,
      content: draft ? (
        <div className="flex flex-col gap-4">
          <AdvancedFields draft={draft} set={set} problems={problems} />
          <p role="status" className="text-sm text-muted-foreground empty:hidden">
            {create.isPending ? t("repoEdit.creating", { key: draft.key }) : ""}
          </p>
          {create.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(create.error)}</AlertDescription>
            </Alert>
          ) : null}
        </div>
      ) : null,
    },
  ];

  return (
    <section className="flex flex-col gap-4">
      <div>
        <BackLink />
      </div>
      <PageHeading title={t(`repoEdit.title.new.${rclass}` as MessageKey)} description={t("repoEdit.description.new")} />
      <div ref={wizard}>
        <FormWizard
          steps={steps}
          currentStep={step}
          onStepChange={(i) => {
            if (i <= step || canReach(i)) setStep(i);
          }}
          onComplete={() => draft && create.mutate(createBody(draft))}
          continueLabel={t("repoEdit.continue")}
          backLabel={t("repoEdit.backStep")}
          completeLabel={t("repoEdit.create")}
        />
      </div>
    </section>
  );
}

// --- Edit ---

export function RepositoryEditPage() {
  const { t } = useI18n();
  const { key = "" } = useParams();
  const location = useLocation();
  const [params, setParams] = useSearchParams();
  const repo = useQuery(queries.repository(key));
  const nav = location.state as { created?: string; converted?: string } | null;
  const created = nav?.created === key;
  const converted = nav?.converted === key;

  useEffect(() => {
    if (repo.data) recordRecentRepo(repo.data.key);
  }, [repo.data]);

  let body: ReactNode;
  if (repo.isPending) body = <Loading />;
  else if (repo.isError) {
    const missing = repo.error instanceof ApiError && (repo.error.status === 404 || repo.error.status === 400);
    body = missing ? (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("repoEdit.notFound", { key })}</EmptyTitle>
        </EmptyHeader>
        <EmptyContent>
          <BackLink />
        </EmptyContent>
      </Empty>
    ) : (
      <ErrorState error={repo.error} onRetry={() => void repo.refetch()} />
    );
  } else if (!isEditable(repo.data.rclass)) body = <OtherClass rclass={repo.data.rclass} />;
  else {
    const tab = params.get("tab") as EditorTab | null;
    body = (
      <EditForm
        // A fresh form when another repository is opened or this one changed class (federation conversion);
        // after a save the draft already matches the new server copy.
        key={`${repo.data.key}:${repo.data.rclass}`}
        config={repo.data}
        tab={tab && tabsFor(repo.data.rclass).includes(tab) ? tab : defaultTab(repo.data.rclass)}
        onTab={(v) =>
          setParams(
            (prev) => {
              const p = new URLSearchParams(prev);
              if (v === defaultTab(repo.data.rclass)) p.delete("tab");
              else p.set("tab", v);
              return p;
            },
            { replace: true },
          )
        }
        created={created}
        converted={converted}
      />
    );
  }

  return (
    <section className="flex flex-col gap-4">
      <div>
        <BackLink />
      </div>
      {repo.data && isEditable(repo.data.rclass) ? null : <PageHeading title={t("repoEdit.title.edit", { key })} />}
      {body}
    </section>
  );
}

function EditForm({
  config,
  tab,
  onTab,
  created,
  converted,
}: {
  config: RepositoryConfig;
  tab: EditorTab;
  onTab: (t: EditorTab) => void;
  created: boolean;
  converted: boolean;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const original = useMemo(() => withDefaults(config), [config]);
  const [draft, setDraft] = useState(original);
  // Only local and federated repositories are converted (into each other). The notice is derived, not stored:
  // the navigation of a conversion can land before or after the new class is read.
  const convertedNote = converted && isStored(config.rclass) ? t(`repoEdit.converted.${config.rclass}` as MessageKey, { key: config.key }) : "";
  const [status, setStatus] = useState(created ? t("repoEdit.created", { key: config.key }) : "");
  const set: Setter = (patch) => setDraft((d) => ({ ...d, ...patch }));
  const members = useVirtualMembers(draft);
  const problems: FieldProblems = { ...fieldProblems(draft), repositories: members.problem };
  const invalid = basicInvalid(problems) || advancedInvalid(problems);
  const diff = configDiff(original, draft);
  const dirty = Object.keys(diff).length > 0;
  const reindex = isStored(draft.rclass) ? reindexPath(draft.packageType, draft.key) : undefined;

  const save = useMutation({
    mutationFn: () => artifactory.updateRepository(config.key, diff),
    onSuccess: async () => {
      setStatus(t("repoEdit.saved", { key: config.key }));
      await client.invalidateQueries({ queryKey: ["repositories"] });
    },
  });
  const reindexing = useMutation({
    mutationFn: () => artifactory.reindex(reindex ?? ""),
    onSuccess: () => setStatus(t("repoEdit.reindex.started", { key: config.key })),
  });
  const tabs = tabsFor(draft.rclass);

  return (
    <form
      className="flex flex-col gap-4"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        if (dirty && !invalid) save.mutate();
      }}
    >
      <PageHeading
        title={t("repoEdit.title.edit", { key: config.key })}
        description={t("repoEdit.description.edit", { type: packageLabel(draft.packageType), class: t(CLASS_KEYS[draft.rclass]) })}
        icon={createElement(packageIcon(draft.packageType), { "aria-hidden": true, className: "size-5" })}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            {dirty ? <Badge variant="outline">{t("repoEdit.unsaved")}</Badge> : null}
            {reindex ? (
              <Button type="button" variant="outline" disabled={reindexing.isPending} onClick={() => reindexing.mutate()}>
                <RefreshCw aria-hidden="true" />
                {t("repoEdit.reindex")}
              </Button>
            ) : null}
            <Button type="button" variant="ghost" disabled={!dirty || save.isPending} onClick={() => setDraft(original)}>
              {t("repoEdit.reset")}
            </Button>
            <Button type="submit" disabled={!dirty || invalid || save.isPending}>
              {save.isPending ? t("repoEdit.saving") : t("repoEdit.save")}
            </Button>
          </div>
        }
      />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status || convertedNote}
      </p>
      {invalid ? (
        <Alert role="alert">
          <AlertDescription>{t("repoEdit.invalid")}</AlertDescription>
        </Alert>
      ) : null}
      {save.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(save.error)}</AlertDescription>
        </Alert>
      ) : null}
      {reindexing.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{t("repoEdit.reindex.failed", { message: message(reindexing.error) })}</AlertDescription>
        </Alert>
      ) : null}
      <Tabs value={tab} onValueChange={(v) => onTab(v as EditorTab)}>
        <TabsList variant="line" aria-label={t("repoEdit.tabs")}>
          {tabs.map((v) => (
            <TabsTrigger key={v} value={v}>
              {t(`repoEdit.tab.${v}` as MessageKey)}
            </TabsTrigger>
          ))}
        </TabsList>
        <TabsContent value="basic" className="pt-2">
          <BasicFields draft={draft} set={set} problems={problems} editing members={members} />
        </TabsContent>
        <TabsContent value="advanced" className="pt-2">
          <AdvancedFields draft={draft} set={set} problems={problems} />
          {config.dockerRouting != null && <DockerRouting key={config.key} config={config} />}
          <RegistryPolicyCard config={config} />
        </TabsContent>
        {tabs.includes("federation") ? (
          <TabsContent value="federation" className="pt-2">
            <FederationTab config={config} draft={draft} set={set} dirty={dirty} />
          </TabsContent>
        ) : null}
        {tabs.includes("multi-site") ? (
          <TabsContent value="multi-site" className="pt-2">
            <MultiSiteTab config={config} dirty={dirty} onReplications={() => onTab("replications")} />
          </TabsContent>
        ) : null}
        {tabs.includes("replications") ? (
          <TabsContent value="replications" className="pt-2">
            <ReplicationsTab config={config} />
          </TabsContent>
        ) : null}
      </Tabs>
    </form>
  );
}
