/**
 * Virtual repository fields (task 3.3): the ordered member list (available ↔
 * selected, drag, buttons or Alt+Arrow to reorder), the effective resolution
 * order, the default deployment repository and the Advanced settings.
 *
 * Members come from `GET /artifactory/api/repositories?packageType=` (every
 * type for `generic`); nested virtuals are followed through their configs
 * (`GET /artifactory/api/repositories/{key}`) to show the resolution order and
 * to refuse a list that would include the repository itself.
 */
import { useQuery } from "@tanstack/react-query";
import { ArrowDown, ArrowUp, GripVertical, ListOrdered, Plus, Route, Upload, Waypoints, X } from "lucide-react";
import { createElement, useEffect, useId, useMemo, useRef, useState, type DragEvent, type KeyboardEvent } from "react";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemMedia, ItemTitle } from "@indentia/ui/primitives/item";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { queries, type RepositoryConfig } from "../api";
import { packageIcon } from "../artifacts/adapter";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import {
  canDeployTo,
  canInclude,
  closesCycle,
  hasExternalDependencies,
  isMavenLike,
  memberProblem,
  move,
  packageLabel,
  POM_CLEANUP,
  resolutionOrder,
  splitPatterns,
  toCandidate,
  type Candidate,
  type FieldProblems,
  type MemberKind,
  type NestedMembers,
} from "./editorModel";
import { numberValue, Sections, SwitchField, TextField, type Setter } from "./fields";

const KIND_KEYS: Record<MemberKind, MessageKey> = {
  local: "repos.view.local",
  remote: "repos.view.remote",
  virtual: "repos.view.virtual",
  federated: "repos.view.federated",
};

/** Member data of a virtual draft; idle for other classes. Called by the page so it can validate. */
export function useVirtualMembers(draft: RepositoryConfig | undefined) {
  const virtual = draft?.rclass === "virtual";
  const type = draft?.packageType.toLowerCase() ?? "";
  const list = useQuery({ ...queries.repositories(type === "generic" ? {} : { packageType: type }), enabled: virtual });
  const key = draft?.key.trim() ?? "";
  const available = useMemo(() => {
    if (!list.data) return undefined;
    const out = new Map<string, Candidate>();
    for (const c of list.data.items.map(toCandidate)) if (canInclude({ key, packageType: type }, c)) out.set(c.key, c);
    return out;
  }, [list.data, key, type]);
  const members = useMemo(() => draft?.repositories ?? [], [draft?.repositories]);
  const anyNested = members.some((k) => available?.get(k)?.kind === "virtual");
  const nestedQuery = useQuery({ ...queries.virtualConfigs(), enabled: virtual && anyNested });
  const nested: NestedMembers = useMemo(() => new Map((nestedQuery.data ?? []).map((c) => [c.key, c.repositories ?? []])), [nestedQuery.data]);
  const problem = virtual && draft ? memberProblem(draft, available, nested) : undefined;
  return { list, available, nested, nestedQuery, problem };
}

export type VirtualMembersData = ReturnType<typeof useVirtualMembers>;

/** Basic tab of a virtual: members, resolution order and deployment target. */
export function VirtualBasicFields({ draft, set, problems, data }: { draft: RepositoryConfig; set: Setter; problems: FieldProblems; data: VirtualMembersData }) {
  const { t } = useI18n();
  if (data.list.isPending) {
    return (
      <FormSectionCard icon={ListOrdered} title={t("repoEdit.section.members")}>
        <Loading />
      </FormSectionCard>
    );
  }
  if (data.list.isError) {
    return (
      <FormSectionCard icon={ListOrdered} title={t("repoEdit.section.members")}>
        <ErrorState error={data.list.error} onRetry={() => void data.list.refetch()} />
      </FormSectionCard>
    );
  }
  const available = data.available ?? new Map<string, Candidate>();
  return (
    <>
      <MemberPicker draft={draft} set={set} problem={problems.repositories} available={available} nested={data.nested} />
      <ResolutionOrder members={draft.repositories ?? []} available={available} nested={data.nested} nestedFailed={data.nestedQuery.isError} />
      <DeployTarget draft={draft} set={set} problem={problems.defaultDeploymentRepo} available={available} />
    </>
  );
}

function KindBadge({ kind }: { kind: MemberKind }) {
  const { t } = useI18n();
  return (
    <Badge variant="outline" className="font-normal">
      {t(KIND_KEYS[kind])}
    </Badge>
  );
}

function MemberPicker({
  draft,
  set,
  problem,
  available,
  nested,
}: {
  draft: RepositoryConfig;
  set: Setter;
  problem: FieldProblems["repositories"];
  available: Map<string, Candidate>;
  nested: NestedMembers;
}) {
  const { t } = useI18n();
  const id = useId();
  const [filter, setFilter] = useState("");
  const [announcement, setAnnouncement] = useState("");
  const [dragFrom, setDragFrom] = useState<number | null>(null);
  const [dropAt, setDropAt] = useState<number | null>(null);
  const listRef = useRef<HTMLOListElement>(null);
  const focusKey = useRef<string | null>(null);
  const selected = draft.repositories ?? [];
  const self = draft.key.trim();

  // After a move the row keeps focus, so a keyboard user can keep moving it.
  useEffect(() => {
    if (!focusKey.current) return;
    const row = [...(listRef.current?.querySelectorAll<HTMLElement>("[data-member]") ?? [])].find((el) => el.dataset.member === focusKey.current);
    row?.focus();
    focusKey.current = null;
  });

  const setMembers = (next: string[]) => {
    const target = String(draft.defaultDeploymentRepo ?? "");
    // The deployment target must stay a member.
    set({ repositories: next, ...(target && !next.includes(target) ? { defaultDeploymentRepo: "" } : {}) });
  };
  const moveTo = (from: number, to: number) => {
    if (to < 0 || to >= selected.length || from === to) return;
    const key = selected[from];
    setMembers(move(selected, from, to));
    focusKey.current = key;
    setAnnouncement(t("repoEdit.members.moved", { key, position: to + 1, count: selected.length }));
  };
  const add = (key: string) => {
    setMembers([...selected, key]);
    setAnnouncement(t("repoEdit.members.added", { key, position: selected.length + 1 }));
  };
  const remove = (key: string) => {
    setMembers(selected.filter((k) => k !== key));
    setAnnouncement(t("repoEdit.members.removed", { key }));
  };
  const onRowKey = (e: KeyboardEvent, i: number) => {
    if (!e.altKey || e.target !== e.currentTarget) return;
    if (e.key === "ArrowUp") moveTo(i, i - 1);
    else if (e.key === "ArrowDown") moveTo(i, i + 1);
    else if (e.key === "Home") moveTo(i, 0);
    else if (e.key === "End") moveTo(i, selected.length - 1);
    else return;
    e.preventDefault();
  };
  const drop = (e: DragEvent, i: number) => {
    e.preventDefault();
    if (dragFrom !== null) moveTo(dragFrom, dragFrom < i ? i - 1 : i);
    setDragFrom(null);
    setDropAt(null);
  };

  const needle = filter.trim().toLowerCase();
  const pool = [...available.values()].filter((c) => !selected.includes(c.key));
  const shown = pool.filter((c) => !needle || c.key.toLowerCase().includes(needle) || (c.description ?? "").toLowerCase().includes(needle));
  const problemText =
    problem === "missing" ? t("repoEdit.members.problem.missing") : problem === "cycle" ? t("repoEdit.members.problem.cycle") : undefined;

  return (
    <FormSectionCard icon={ListOrdered} title={t("repoEdit.section.members")} description={t("repoEdit.section.members.hint")}>
      <div className="grid gap-4 lg:grid-cols-2">
        <div className="flex min-w-0 flex-col gap-2">
          <h3 id={`${id}-avail`} className="text-sm font-medium">
            {t("repoEdit.members.available")}
          </h3>
          <Input
            type="search"
            aria-label={t("repoEdit.members.filter")}
            placeholder={t("repoEdit.members.filter")}
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
          />
          {shown.length === 0 ? (
            <p className="rounded-md border border-dashed p-4 text-sm text-muted-foreground">
              {pool.length === 0 ? t("repoEdit.members.noneAvailable", { type: packageLabel(draft.packageType) }) : t("repoEdit.members.noMatch")}
            </p>
          ) : (
            <ItemGroup role="list" aria-labelledby={`${id}-avail`} className="max-h-80 gap-1 overflow-y-auto">
              {shown.map((c) => (
                <Item key={c.key} role="listitem" size="sm" variant="outline">
                  <ItemMedia variant="icon">{createElement(packageIcon(c.packageType), { "aria-hidden": true })}</ItemMedia>
                  <ItemContent className="min-w-0">
                    <ItemTitle className="break-all">{c.key}</ItemTitle>
                    {c.description ? <ItemDescription>{c.description}</ItemDescription> : null}
                  </ItemContent>
                  <ItemActions>
                    <KindBadge kind={c.kind} />
                    <Button type="button" variant="ghost" size="icon-sm" aria-label={t("repoEdit.members.add", { key: c.key })} onClick={() => add(c.key)}>
                      <Plus aria-hidden="true" />
                    </Button>
                  </ItemActions>
                </Item>
              ))}
            </ItemGroup>
          )}
        </div>
        <div className="flex min-w-0 flex-col gap-2">
          <h3 id={`${id}-sel`} className="text-sm font-medium">
            {t("repoEdit.members.selected")}
          </h3>
          <p id={`${id}-keys`} className="text-xs text-muted-foreground">
            {t("repoEdit.members.keys")}
          </p>
          {selected.length === 0 ? (
            <p className="rounded-md border border-dashed p-4 text-sm text-muted-foreground">{t("repoEdit.members.none")}</p>
          ) : (
            <ol ref={listRef} aria-labelledby={`${id}-sel`} className="flex flex-col gap-1">
              {selected.map((key, i) => {
                const c = available.get(key);
                const loops = Boolean(self && c?.kind === "virtual" && closesCycle(self, key, nested));
                return (
                  <li key={key}>
                    <Item
                      size="sm"
                      variant="outline"
                      role="group"
                      tabIndex={0}
                      data-member={key}
                      aria-label={t("repoEdit.members.row", { key, position: i + 1, count: selected.length })}
                      aria-describedby={`${id}-keys`}
                      draggable
                      onDragStart={(e) => {
                        setDragFrom(i);
                        e.dataTransfer.effectAllowed = "move";
                        e.dataTransfer.setData("text/plain", key);
                      }}
                      onDragOver={(e) => {
                        e.preventDefault();
                        setDropAt(i);
                      }}
                      onDragEnd={() => {
                        setDragFrom(null);
                        setDropAt(null);
                      }}
                      onDrop={(e) => drop(e, i)}
                      onKeyDown={(e) => onRowKey(e, i)}
                      className={[
                        "cursor-grab focus-visible:ring-2 focus-visible:ring-ring",
                        dragFrom === i ? "opacity-50" : "",
                        dropAt === i && dragFrom !== null && dragFrom !== i ? "border-primary" : "",
                        !c || loops ? "border-destructive" : "",
                      ].join(" ")}
                    >
                      <ItemMedia variant="icon">
                        <GripVertical aria-hidden="true" className="text-muted-foreground" />
                      </ItemMedia>
                      <ItemContent className="min-w-0">
                        <ItemTitle className="break-all">
                          <span aria-hidden="true" className="tabular-nums text-muted-foreground">
                            {i + 1}.
                          </span>
                          {key}
                        </ItemTitle>
                      </ItemContent>
                      <ItemActions className="flex-wrap justify-end">
                        {c ? <KindBadge kind={c.kind} /> : <Badge variant="destructive">{t("repoEdit.members.missing")}</Badge>}
                        {loops ? <Badge variant="destructive">{t("repoEdit.members.cycleBadge")}</Badge> : null}
                        {key === draft.defaultDeploymentRepo ? <Badge variant="secondary">{t("repoEdit.members.deployBadge")}</Badge> : null}
                        <Button type="button" variant="ghost" size="icon-sm" disabled={i === 0} aria-label={t("repoEdit.members.up", { key })} onClick={() => moveTo(i, i - 1)}>
                          <ArrowUp aria-hidden="true" />
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon-sm"
                          disabled={i === selected.length - 1}
                          aria-label={t("repoEdit.members.down", { key })}
                          onClick={() => moveTo(i, i + 1)}
                        >
                          <ArrowDown aria-hidden="true" />
                        </Button>
                        <Button type="button" variant="ghost" size="icon-sm" aria-label={t("repoEdit.members.remove", { key })} onClick={() => remove(key)}>
                          <X aria-hidden="true" />
                        </Button>
                      </ItemActions>
                    </Item>
                  </li>
                );
              })}
            </ol>
          )}
          <p role="status" className="sr-only">
            {announcement}
          </p>
        </div>
      </div>
      {problemText ? (
        <Alert variant="destructive" role="alert" className="mt-4">
          <AlertDescription>{problemText}</AlertDescription>
        </Alert>
      ) : null}
    </FormSectionCard>
  );
}

function ResolutionOrder({
  members,
  available,
  nested,
  nestedFailed,
}: {
  members: string[];
  available: Map<string, Candidate>;
  nested: NestedMembers;
  nestedFailed: boolean;
}) {
  const { t } = useI18n();
  const steps = resolutionOrder(members, available, nested);
  return (
    <FormSectionCard icon={Route} title={t("repoEdit.section.order")} description={t("repoEdit.section.order.hint")}>
      {nestedFailed ? (
        <Alert role="alert" className="mb-3">
          <AlertDescription>{t("repoEdit.order.nestedFailed")}</AlertDescription>
        </Alert>
      ) : null}
      {steps.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("repoEdit.order.none")}</p>
      ) : (
        <ol aria-label={t("repoEdit.section.order")} className="flex list-decimal flex-col gap-1 pl-6 text-sm">
          {steps.map((s) => (
            <li key={s.key} className="pl-1">
              <span className="font-mono">{s.key}</span> <span className="text-muted-foreground">({t(KIND_KEYS[s.kind])})</span>
              {s.via ? <span className="text-muted-foreground"> · {t("repoEdit.order.via", { key: s.via })}</span> : null}
            </li>
          ))}
        </ol>
      )}
    </FormSectionCard>
  );
}

function DeployTarget({
  draft,
  set,
  problem,
  available,
}: {
  draft: RepositoryConfig;
  set: Setter;
  problem: FieldProblems["defaultDeploymentRepo"];
  available: Map<string, Candidate>;
}) {
  const { t } = useI18n();
  const id = useId();
  const value = String(draft.defaultDeploymentRepo ?? "");
  const options = (draft.repositories ?? []).filter((k) => canDeployTo(available.get(k)));
  return (
    <FormSectionCard icon={Upload} title={t("repoEdit.section.deploy")}>
      <Field data-invalid={!!problem} className="max-w-md">
        <FieldLabel htmlFor={`${id}-deploy`}>{t("repoEdit.field.deployTarget")}</FieldLabel>
        <NativeSelect
          id={`${id}-deploy`}
          value={value}
          aria-invalid={problem ? true : undefined}
          aria-describedby={`${id}-deploy-note`}
          onChange={(e) => set({ defaultDeploymentRepo: e.target.value })}
        >
          <NativeSelectOption value="">{t("repoEdit.field.deployTarget.none")}</NativeSelectOption>
          {[...new Set([...(value ? [value] : []), ...options])].map((k) => (
            <NativeSelectOption key={k} value={k}>
              {k}
            </NativeSelectOption>
          ))}
        </NativeSelect>
        {problem ? (
          <FieldError id={`${id}-deploy-note`}>{t("repoEdit.field.deployTarget.notMember")}</FieldError>
        ) : (
          <FieldDescription id={`${id}-deploy-note`}>
            {options.length ? t("repoEdit.field.deployTarget.hint") : t("repoEdit.field.deployTarget.noLocal")}
          </FieldDescription>
        )}
      </Field>
    </FormSectionCard>
  );
}

/** Pattern list typed as text; the text is kept while it still means the stored list. */
function PatternsField({ id, label, hint, value, onChange }: { id: string; label: string; hint: string; value: string[]; onChange: (v: string[]) => void }) {
  const [text, setText] = useState(value.join(", "));
  const shown = JSON.stringify(splitPatterns(text)) === JSON.stringify(value) ? text : value.join(", ");
  return (
    <TextField
      id={id}
      label={label}
      hint={hint}
      value={shown}
      multiline
      onChange={(v) => {
        setText(v);
        onChange(splitPatterns(v));
      }}
    />
  );
}

/** Advanced tab of a virtual. */
export function VirtualAdvancedFields({ draft, set, problems }: { draft: RepositoryConfig; set: Setter; problems: FieldProblems }) {
  const { t } = useI18n();
  const id = useId();
  const maven = isMavenLike(draft.packageType);
  const external = hasExternalDependencies(draft.packageType);
  return (
    <Sections>
      <FormSectionCard icon={Waypoints} title={t("repoEdit.section.resolution")}>
        <div className="flex flex-col gap-3">
          <SwitchField
            id={`${id}-remote`}
            label={t("repoEdit.field.remoteForInstances")}
            hint={t("repoEdit.field.remoteForInstances.hint")}
            checked={Boolean(draft.artifactoryRequestsCanRetrieveRemoteArtifacts)}
            onChange={(v) => set({ artifactoryRequestsCanRetrieveRemoteArtifacts: v })}
          />
          <div className="max-w-xs">
            <TextField
              id={`${id}-cache`}
              label={t("repoEdit.field.virtualRetrievalCachePeriodSecs")}
              hint={t("repoEdit.field.virtualRetrievalCachePeriodSecs.hint")}
              value={String(draft.virtualRetrievalCachePeriodSecs ?? "")}
              error={problems.virtualRetrievalCachePeriodSecs ? t("repoEdit.number.invalid") : undefined}
              onChange={(v) => set({ virtualRetrievalCachePeriodSecs: numberValue(v) })}
            />
          </div>
        </div>
      </FormSectionCard>
      {maven ? (
        <FormSectionCard icon={ListOrdered} title={t("repoEdit.section.mavenVirtual")}>
          <div className="flex flex-col gap-3">
            <Field className="max-w-md">
              <FieldLabel htmlFor={`${id}-pom`}>{t("repoEdit.field.pomCleanup")}</FieldLabel>
              <NativeSelect
                id={`${id}-pom`}
                value={String(draft.pomRepositoryReferencesCleanupPolicy ?? "discard_active_reference")}
                onChange={(e) => set({ pomRepositoryReferencesCleanupPolicy: e.target.value })}
              >
                {POM_CLEANUP.map((p) => (
                  <NativeSelectOption key={p} value={p}>
                    {t(`repoEdit.pomCleanup.${p}` as MessageKey)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>
            <SwitchField
              id={`${id}-auth`}
              label={t("repoEdit.field.forceMavenAuth")}
              hint={t("repoEdit.field.forceMavenAuth.hint")}
              checked={Boolean(draft.forceMavenAuthentication)}
              onChange={(v) => set({ forceMavenAuthentication: v })}
            />
          </div>
        </FormSectionCard>
      ) : null}
      {external ? (
        <FormSectionCard icon={Route} title={t("repoEdit.section.externalDeps")}>
          <div className="flex flex-col gap-3">
            <SwitchField
              id={`${id}-ext`}
              label={t("repoEdit.field.externalDeps")}
              hint={t("repoEdit.field.externalDeps.hint")}
              checked={Boolean(draft.externalDependenciesEnabled)}
              onChange={(v) => set({ externalDependenciesEnabled: v })}
            />
            {draft.externalDependenciesEnabled ? (
              <PatternsField
                id={`${id}-extp`}
                label={t("repoEdit.field.externalDepsPatterns")}
                hint={t("repoEdit.field.externalDepsPatterns.hint")}
                value={Array.isArray(draft.externalDependenciesPatterns) ? (draft.externalDependenciesPatterns as string[]) : []}
                onChange={(v) => set({ externalDependenciesPatterns: v })}
              />
            ) : null}
          </div>
        </FormSectionCard>
      ) : null}
    </Sections>
  );
}
