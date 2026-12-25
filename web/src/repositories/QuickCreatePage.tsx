/**
 * Quick repository creation (task 3.4), `/admin/repositories/new/quick`:
 * choose package types and a name prefix, then create a local, a remote
 * (with the type's usual upstream) and a virtual over both for each type
 * with `PUT /artifactory/api/repositories/{key}`. The planned keys are
 * checked with `GET …/repositories/existence`; the result lists every
 * repository with its own outcome.
 */
import { useQueries, useQueryClient } from "@tanstack/react-query";
import { Globe, Settings2 } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { Link } from "react-router";
import { ActivityFeed, type ActivityItem } from "@indentia/ui/ops/data";
import { FormSectionCard, FormWizard, OptionCardGroup } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "@indentia/ui/primitives/item";
import { artifactory } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { packageIcon } from "../artifacts/adapter";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { packageLabel } from "./editorModel";
import { TextField } from "./fields";
import { editUrl, recordRecentRepo } from "./model";
import {
  DEFAULT_UPSTREAM,
  plannedRepos,
  prefixProblem,
  PREFIX_MAX,
  QUICK_TYPES,
  runQuick,
  urlProblems,
  type PlannedRepo,
  type QuickResult,
  type QuickStatus,
} from "./quickModel";
import { BackLink, useDebounced, useLabelled } from "./RepositoryEditorPage";

type KeyState = "checking" | "free" | "taken" | "unknown";

/** Existence of every planned key (debounced with the prefix); a failed check lets the key through. */
function useKeyStates(planned: PlannedRepo[], enabled: boolean): Map<string, KeyState> {
  const results = useQueries({
    queries: planned.map((p) => ({
      queryKey: ["repositories", "existence", p.key],
      queryFn: ({ signal }: { signal: AbortSignal }) => artifactory.repositoryExists(p.key, signal),
      enabled,
      retry: false,
      staleTime: 0,
    })),
  });
  return new Map(
    planned.map((p, i) => {
      const q = results[i];
      const s: KeyState = !enabled || q.isPending ? "checking" : q.isError ? "unknown" : q.data?.exists ? "taken" : "free";
      return [p.key, s];
    }),
  );
}

const CLASS_LABEL: Record<PlannedRepo["rclass"], MessageKey> = {
  local: "repos.view.local",
  remote: "repos.view.remote",
  virtual: "repos.view.virtual",
};

const ACTIVITY: Record<QuickStatus, ActivityItem["status"]> = {
  queued: "queued",
  running: "running",
  done: "done",
  error: "error",
  skipped: "error",
};

export function QuickCreatePage() {
  const { t } = useI18n();
  const id = useId();
  const client = useQueryClient();
  const [project] = useProjectScope();
  const [step, setStep] = useState(0);
  const [types, setTypes] = useState<string[]>([]);
  const [prefix, setPrefix] = useState("");
  const [urls, setUrls] = useState<Record<string, string>>({ ...DEFAULT_UPSTREAM });
  const [results, setResults] = useState<QuickResult[] | undefined>();
  const [running, setRunning] = useState(false);
  const wizard = useLabelled('nav[aria-label="Wizard steps"]', t("repoEdit.steps"));
  const typeGroup = useRef<HTMLDivElement>(null);

  // Toggle cards are a multi-select, not a radio group (UI-GAPS 3.4).
  useEffect(() => {
    const group = typeGroup.current?.querySelector('[role="radiogroup"]');
    group?.setAttribute("role", "group");
    typeGroup.current?.querySelector('[role="group"]')?.setAttribute("aria-label", t("quick.step.types"));
  });

  const trimmed = prefix.trim();
  const debounced = useDebounced(trimmed);
  const pProblem = prefixProblem(prefix);
  const planned = plannedRepos(trimmed, types);
  const keys = useKeyStates(planned, !pProblem && debounced === trimmed && step >= 1 && !results);
  const uProblems = urlProblems(types, urls);
  const taken = planned.filter((p) => keys.get(p.key) === "taken");
  const checking = planned.some((p) => keys.get(p.key) === "checking");
  const valid = [types.length > 0, types.length > 0 && !pProblem && Object.keys(uProblems).length === 0 && taken.length === 0 && !checking, !running];
  const canReach = (i: number) => valid.slice(0, i).every(Boolean);

  const start = async () => {
    setRunning(true);
    const done = await runQuick(planned, urls, (c) => artifactory.createRepository(c), setResults);
    for (const r of done) if (r.status === "done") recordRecentRepo(r.key);
    setRunning(false);
    await client.invalidateQueries({ queryKey: ["repositories"] });
  };

  const reset = () => {
    setResults(undefined);
    setTypes([]);
    setPrefix("");
    setUrls({ ...DEFAULT_UPSTREAM });
    setStep(0);
  };

  const keyNote: Record<KeyState, MessageKey> = {
    checking: "quick.key.checking",
    free: "quick.key.free",
    taken: "quick.key.taken",
    unknown: "quick.key.unknown",
  };
  const prefixNote: Record<NonNullable<typeof pProblem>, MessageKey> = {
    required: "quick.prefix.required",
    length: "quick.prefix.length",
    chars: "repoEdit.key.chars",
  };
  const showPrefixError = Boolean(pProblem) && !(pProblem === "required" && prefix === "");

  const plannedList = (withState: boolean) => (
    <ItemGroup aria-label={t("quick.planned")} className="gap-1">
      {types.map((type) => (
        <Item key={type} variant="outline" size="sm" role="listitem">
          <ItemContent>
            <ItemTitle>{packageLabel(type)}</ItemTitle>
            <ItemDescription className="flex flex-wrap gap-x-4 gap-y-1">
              {planned
                .filter((p) => p.packageType === type)
                .map((p) => {
                  const s = keys.get(p.key) ?? "checking";
                  return (
                    <span key={p.key} className="inline-flex items-center gap-1">
                      <code className="font-mono text-xs">{p.key}</code>
                      {withState && trimmed && !pProblem ? (
                        <Badge variant={s === "taken" ? "destructive" : "outline"}>{t(keyNote[s])}</Badge>
                      ) : null}
                    </span>
                  );
                })}
            </ItemDescription>
          </ItemContent>
          {withState ? null : (
            <ItemActions>
              <span className="max-w-64 truncate text-xs text-muted-foreground">{urls[type]}</span>
            </ItemActions>
          )}
        </Item>
      ))}
    </ItemGroup>
  );

  const steps = [
    {
      id: "types",
      title: t("quick.step.types"),
      description: t("quick.step.types.hint"),
      valid: valid[0],
      content: (
        <div ref={typeGroup} className="flex flex-col gap-3">
          <OptionCardGroup
            className="grid grid-cols-1 gap-2 sm:grid-cols-2 lg:grid-cols-3"
            options={QUICK_TYPES.map((type) => ({
              id: type,
              title: packageLabel(type),
              icon: packageIcon(type),
              control: "toggle" as const,
              enabled: types.includes(type),
            }))}
            onToggle={(type, on) => setTypes((cur) => (on ? QUICK_TYPES.filter((x) => x === type || cur.includes(x)) : cur.filter((x) => x !== type)))}
          />
          <p role="status" className="text-sm text-muted-foreground">
            {t("quick.selected", { count: types.length })}
          </p>
        </div>
      ),
    },
    {
      id: "names",
      title: t("quick.step.names"),
      description: t("quick.step.names.hint"),
      valid: valid[1],
      content: (
        <div className="flex flex-col gap-4">
          <FormSectionCard icon={Settings2} title={t("quick.section.names")}>
            <div className="flex flex-col gap-4">
              <Field data-invalid={showPrefixError}>
                <FieldLabel htmlFor={`${id}-prefix`}>{t("quick.prefix")}</FieldLabel>
                <Input
                  id={`${id}-prefix`}
                  value={prefix}
                  required
                  maxLength={PREFIX_MAX + 10}
                  autoComplete="off"
                  spellCheck={false}
                  aria-invalid={showPrefixError || undefined}
                  aria-describedby={`${id}-prefix-hint${showPrefixError ? ` ${id}-prefix-err` : ""}`}
                  onChange={(e) => setPrefix(e.target.value)}
                />
                <FieldDescription id={`${id}-prefix-hint`}>{t("quick.prefix.hint", { max: PREFIX_MAX })}</FieldDescription>
                {showPrefixError && pProblem ? <FieldError id={`${id}-prefix-err`}>{t(prefixNote[pProblem])}</FieldError> : null}
              </Field>
              {plannedList(true)}
              {taken.length > 0 ? (
                <Alert role="alert">
                  <AlertDescription>{t("quick.taken", { keys: taken.map((p) => p.key).join(", ") })}</AlertDescription>
                </Alert>
              ) : null}
            </div>
          </FormSectionCard>
          <FormSectionCard icon={Globe} title={t("quick.section.upstreams")} description={t("quick.section.upstreams.hint")}>
            <div className="grid gap-4 md:grid-cols-2">
              {types.map((type) => {
                const p = uProblems[type];
                return (
                  <TextField
                    key={type}
                    id={`${id}-url-${type}`}
                    label={t("quick.upstream", { type: packageLabel(type) })}
                    value={urls[type] ?? ""}
                    onChange={(v) => setUrls((u) => ({ ...u, [type]: v }))}
                    error={p === "required" ? t("repoEdit.url.required") : p ? t("repoEdit.url.invalid") : undefined}
                    type="url"
                  />
                );
              })}
            </div>
          </FormSectionCard>
        </div>
      ),
    },
    {
      id: "review",
      title: t("quick.step.review"),
      valid: valid[2],
      content: (
        <div className="flex flex-col gap-3">
          <p className="text-sm">{t("quick.review", { count: planned.length, types: types.length })}</p>
          {plannedList(false)}
        </div>
      ),
    },
  ];

  if (results) {
    const done = results.filter((r) => r.status === "done");
    const failed = results.filter((r) => r.status === "error" || r.status === "skipped");
    const items: ActivityItem[] = results.map((r) => ({
      id: r.key,
      label: r.key,
      sublabel: `${t(CLASS_LABEL[r.rclass])} · ${r.status === "error" ? (r.message ?? t("quick.status.error")) : t(`quick.status.${r.status}` as MessageKey)}`,
      status: ACTIVITY[r.status],
    }));
    return (
      <section className="flex flex-col gap-4">
        <div>
          <BackLink />
        </div>
        <PageHeading title={t("quick.title")} description={t("quick.description")} />
        <p role="status" className="text-sm">
          {running ? t("quick.running", { done: done.length + failed.length, total: results.length }) : t("quick.finished", { done: done.length, total: results.length })}
        </p>
        {!running && failed.length > 0 ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{t("quick.failed", { count: failed.length })}</AlertDescription>
          </Alert>
        ) : null}
        <FormSectionCard title={t("quick.results")}>
          <ActivityFeed items={items} />
        </FormSectionCard>
        {!running && done.length > 0 ? (
          <nav aria-label={t("quick.open")}>
            <ul className="flex flex-wrap gap-2">
              {done.map((r) => (
                <li key={r.key}>
                  <Button asChild variant="outline" size="sm">
                    <Link to={withScope(editUrl(r), project)}>{t("quick.openRepo", { key: r.key })}</Link>
                  </Button>
                </li>
              ))}
            </ul>
          </nav>
        ) : null}
        {!running ? (
          <div className="flex gap-2">
            <Button type="button" variant="outline" onClick={reset}>
              {t("quick.again")}
            </Button>
          </div>
        ) : null}
      </section>
    );
  }

  return (
    <section className="flex flex-col gap-4">
      <div>
        <BackLink />
      </div>
      <PageHeading title={t("quick.title")} description={t("quick.description")} />
      <div ref={wizard}>
        <FormWizard
          steps={steps}
          currentStep={step}
          onStepChange={(i) => {
            if (i <= step || canReach(i)) setStep(i);
          }}
          onComplete={() => void start()}
          continueLabel={t("repoEdit.continue")}
          backLabel={t("repoEdit.backStep")}
          completeLabel={t("quick.create")}
        />
      </div>
    </section>
  );
}
