/**
 * `/admin/settings/packages` (task 3.8): global switches per package type
 * (`<packageSettings>`), the Maven indexer (enabled, schedule, included
 * repositories, run now) and restoring the layout a Hugging Face repository
 * had before its layout was migrated.
 */
import { useMutation, useQuery, type UseQueryResult } from "@tanstack/react-query";
import { Boxes, History, ListChecks, Play } from "lucide-react";
import { useId, useState } from "react";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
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
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Field, FieldDescription, FieldLabel } from "@indentia/ui/primitives/field";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { artifactory, queries, type MavenIndexer, type PackageSettings, type Page, type RepositorySummary } from "../api";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField } from "../repositories/fields";
import { CronField } from "../repositories/ReplicationsTab";
import { cronProblem } from "../repositories/replicationModel";
import {
  indexerPatch,
  INDEXABLE_TYPES,
  isHuggingFace,
  PACKAGE_SWITCHES,
  PACKAGE_TYPES_WITH_SWITCHES,
  packageSettingsPatch,
  switchValue,
  type ConfigSections,
} from "./configModel";
import { message, StatusLine } from "./shared";
import { useConfigPatch, useConfigSections } from "./useConfig";

const TYPE_KEYS: Record<string, MessageKey> = { rpm: "pkgset.type.rpm", npm: "pkgset.type.npm", pypi: "pkgset.type.pypi" };

export function PackageSettingsPage() {
  const { t } = useI18n();
  const config = useConfigSections();
  const repos = useQuery(queries.repositories({}));
  // Kept here: the forms remount after a save, and the result line must survive that.
  const [switchesDone, setSwitchesDone] = useState("");
  const [indexerDone, setIndexerDone] = useState("");

  let body;
  if (config.isPending) body = <Loading />;
  else if (config.isError) body = <ErrorState error={config.error} onRetry={() => void config.refetch()} />;
  else
    body = (
      <>
        {/* Remount with the stored values after each save, so the forms start from what the server keeps. */}
        <Switches key={JSON.stringify(config.data.packages)} stored={config.data.packages} done={switchesDone} setDone={setSwitchesDone} />
        <Indexer key={JSON.stringify(config.data.indexer)} stored={config.data.indexer} repos={repos} done={indexerDone} setDone={setIndexerDone} />
      </>
    );

  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("pkgset.title")} description={t("pkgset.description")} />
      {body}
      {/* Restoring a Hugging Face layout: only on a server that routes it. */}
      {served("POST /artifactory/api/artifactactions/restore_layout") ? <RestoreLayout repos={repos} /> : null}
    </section>
  );
}

type Done = { done: string; setDone: (s: string) => void };

function Switches({ stored, done, setDone }: { stored: PackageSettings } & Done) {
  const { t } = useI18n();
  const id = useId();
  const [draft, setDraft] = useState<PackageSettings>(() => structuredClone(stored));
  const patch = packageSettingsPatch(stored, draft);
  const save = useConfigPatch(
    (p: Record<string, unknown>) => p,
    () => setDone(t("pkgset.saved")),
  );
  const set = (type: string, key: string, v: boolean) => {
    setDone("");
    setDraft((d) => ({ ...d, [type]: { ...d[type], [key]: v } }));
  };

  return (
    <form
      noValidate
      aria-labelledby={`${id}-h`}
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        if (patch && !save.isPending) save.mutate(patch);
      }}
    >
      <h2 id={`${id}-h`} className="text-lg font-semibold">
        {t("pkgset.switches")}
      </h2>
      <div className="grid gap-4 lg:grid-cols-3">
        {PACKAGE_TYPES_WITH_SWITCHES.map((type) => (
          <FormSectionCard key={type} icon={Boxes} title={t(TYPE_KEYS[type] ?? "pkgset.type.other")}>
            <div className="flex flex-col gap-2">
              {PACKAGE_SWITCHES.filter((s) => s.type === type).map((s) => (
                <SwitchField
                  key={s.key}
                  id={`${id}-${type}-${s.key}`}
                  label={t(s.label)}
                  hint={t(s.hint)}
                  checked={switchValue(draft, type, s.key)}
                  onChange={(v) => set(type, s.key, v)}
                />
              ))}
            </div>
          </FormSectionCard>
        ))}
      </div>
      <StatusLine text={save.isPending ? t("settings.saving") : done} />
      {save.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(save.error)}</AlertDescription>
        </Alert>
      ) : null}
      <div className="flex items-center justify-end gap-2">
        {patch ? <span className="text-sm text-muted-foreground">{t("settings.unsaved")}</span> : null}
        <Button type="button" variant="ghost" disabled={!patch || save.isPending} onClick={() => setDraft(structuredClone(stored))}>
          {t("settings.discard")}
        </Button>
        <Button type="submit" disabled={!patch || save.isPending}>
          {t("pkgset.save")}
        </Button>
      </div>
    </form>
  );
}

type ReposQuery = UseQueryResult<Page<RepositorySummary>>;

function Indexer({ stored, repos, done, setDone }: { stored: ConfigSections["indexer"]; repos: ReposQuery } & Done) {
  const { t } = useI18n();
  const id = useId();
  const [draft, setDraft] = useState<MavenIndexer>(() => structuredClone(stored));
  const [touched, setTouched] = useState(false);
  const save = useConfigPatch(
    (ix: MavenIndexer) => indexerPatch(ix),
    () => setDone(t("indexer.saved")),
  );
  const run = useMutation({
    mutationFn: () => artifactory.runMavenIndexer(stored.includedRepositories),
    onMutate: () => setDone(""),
    onSuccess: () => setDone(t("indexer.run.done", { count: stored.includedRepositories.length })),
  });
  const edit = (next: (d: MavenIndexer) => MavenIndexer) => {
    setDone("");
    setDraft(next);
  };
  const cronBad = draft.enabled && Boolean(cronProblem(draft.cronExp));
  const changed = JSON.stringify(indexerPatch(draft)) !== JSON.stringify(indexerPatch(stored));

  const candidates = (repos.data?.items ?? []).filter((r) => INDEXABLE_TYPES.includes(r.packageType.toLowerCase()));
  // Included repositories that no longer exist stay listed, so they can be taken out.
  const listed = [...candidates.map((r) => r.key), ...draft.includedRepositories.filter((k) => !candidates.some((r) => r.key === k))].sort();
  const toggle = (key: string, on: boolean) =>
    edit((d) => ({
      ...d,
      includedRepositories: on ? [...d.includedRepositories, key].sort() : d.includedRepositories.filter((k) => k !== key),
    }));
  const typeOf = (key: string) => candidates.find((r) => r.key === key);

  return (
    <form
      noValidate
      className="flex flex-col gap-4"
      aria-labelledby={`${id}-h`}
      onSubmit={(e) => {
        e.preventDefault();
        setTouched(true);
        if (!cronBad && changed && !save.isPending) save.mutate({ ...draft, cronExp: draft.cronExp.trim() });
      }}
    >
      <h2 id={`${id}-h`} className="text-lg font-semibold">
        {t("indexer.title")}
      </h2>
      <FormSectionCard
        icon={ListChecks}
        title={t("indexer.card")}
        description={t("indexer.description")}
        learnMore={
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={run.isPending || stored.includedRepositories.length === 0}
            onClick={() => run.mutate()}
          >
            <Play aria-hidden="true" />
            {run.isPending ? t("indexer.run.pending") : t("indexer.run")}
          </Button>
        }
      >
        <div className="flex flex-col gap-4">
          <SwitchField id={`${id}-enabled`} label={t("indexer.enabled")} hint={t("indexer.enabled.hint")} checked={draft.enabled} onChange={(v) => edit((d) => ({ ...d, enabled: v }))} />
          <CronField
            id={`${id}-cron`}
            label={t("indexer.cron")}
            value={draft.cronExp}
            onChange={(v) => edit((d) => ({ ...d, cronExp: v }))}
            touched={touched}
            disabled={!draft.enabled}
          />
          <fieldset className="flex flex-col gap-2">
            <legend className="mb-1 text-sm font-medium">{t("indexer.repos")}</legend>
            <p className="text-xs text-muted-foreground">{t("indexer.repos.hint")}</p>
            {repos.isPending ? (
              <Loading />
            ) : repos.isError ? (
              <ErrorState error={repos.error} onRetry={() => void repos.refetch()} />
            ) : listed.length === 0 ? (
              <p className="text-sm text-muted-foreground">{t("indexer.repos.none")}</p>
            ) : (
              <ul className="grid gap-2 sm:grid-cols-2">
                {listed.map((key) => {
                  const r = typeOf(key);
                  return (
                    <li key={key}>
                      <label className="flex items-center gap-2 text-sm">
                        <Checkbox checked={draft.includedRepositories.includes(key)} onCheckedChange={(c) => toggle(key, c === true)} />
                        <span className="font-medium">{key}</span>
                        <span className="text-xs text-muted-foreground">{r ? `${r.packageType} · ${r.type.toLowerCase()}` : t("indexer.repos.missing")}</span>
                      </label>
                    </li>
                  );
                })}
              </ul>
            )}
            <p className="text-xs text-muted-foreground" aria-live="polite">
              {t("indexer.repos.count", { count: draft.includedRepositories.length })}
            </p>
          </fieldset>
        </div>
      </FormSectionCard>
      <StatusLine text={save.isPending ? t("settings.saving") : done} />
      {save.isError || run.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(save.error ?? run.error)}</AlertDescription>
        </Alert>
      ) : null}
      <div className="flex items-center justify-end gap-2">
        {changed ? <span className="text-sm text-muted-foreground">{t("settings.unsaved")}</span> : null}
        <Button type="button" variant="ghost" disabled={!changed || save.isPending} onClick={() => setDraft(structuredClone(stored))}>
          {t("settings.discard")}
        </Button>
        <Button type="submit" disabled={!changed || save.isPending}>
          {t("indexer.save")}
        </Button>
      </div>
    </form>
  );
}

function RestoreLayout({ repos }: { repos: ReposQuery }) {
  const { t } = useI18n();
  const id = useId();
  const hf = (repos.data?.items ?? []).filter((r) => isHuggingFace(r.packageType) && r.type.toUpperCase() !== "VIRTUAL");
  const [picked, setPicked] = useState("");
  const [confirm, setConfirm] = useState(false);
  const target = picked || hf[0]?.key || "";
  const restore = useMutation({
    mutationFn: (key: string) => artifactory.restoreLayout(key),
  });

  return (
    <section aria-labelledby={`${id}-h`} className="flex flex-col gap-4">
      <h2 id={`${id}-h`} className="text-lg font-semibold">
        {t("restore.title")}
      </h2>
      <FormSectionCard icon={History} title={t("restore.card")} description={t("restore.description")}>
        {repos.isPending ? (
          <Loading />
        ) : repos.isError ? (
          <ErrorState error={repos.error} onRetry={() => void repos.refetch()} />
        ) : hf.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("restore.none")}</p>
        ) : (
          <div className="flex flex-col gap-2 sm:flex-row sm:items-end">
            <Field className="flex-1">
              <FieldLabel htmlFor={`${id}-repo`}>{t("restore.repo")}</FieldLabel>
              <NativeSelect id={`${id}-repo`} value={target} aria-describedby={`${id}-repo-hint`} onChange={(e) => setPicked(e.target.value)}>
                {hf.map((r) => (
                  <NativeSelectOption key={r.key} value={r.key}>
                    {r.key}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
              <FieldDescription id={`${id}-repo-hint`}>{t("restore.repo.hint")}</FieldDescription>
            </Field>
            <Button
              type="button"
              variant="outline"
              disabled={!target || restore.isPending}
              onClick={() => {
                restore.reset();
                setConfirm(true);
              }}
            >
              <History aria-hidden="true" />
              {restore.isPending ? t("restore.pending") : t("restore.button")}
            </Button>
          </div>
        )}
        <StatusLine text={restore.isSuccess ? (restore.data?.trim() || t("restore.done", { key: restore.variables ?? "" })) : ""} />
        {restore.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{message(restore.error)}</AlertDescription>
          </Alert>
        ) : null}
      </FormSectionCard>
      <AlertDialog open={confirm} onOpenChange={setConfirm}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("restore.confirm.title", { key: target })}</AlertDialogTitle>
            <AlertDialogDescription>{t("restore.confirm.description")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction onClick={() => target && restore.mutate(target)}>{t("restore.button")}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}
