import { useId, useMemo, useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { Wrench } from "lucide-react";
import { CodeBlock } from "@indentia/ui/ops/agentic";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Field, FieldDescription, FieldLabel } from "@indentia/ui/primitives/field";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOptGroup, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Switch } from "@indentia/ui/primitives/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { access, queries, type CreateTokenResponse, type RepositorySummary } from "../api";
import { useProjectScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { buildSnippets, dockerConnectorOf, dockerUnrouted, familyOf, parseBaseUrl, repoSnippets, repoUrlFor, type SetupTab, type TabContent } from "./model";

/** Select value of the build-info target; repositories are `repo:<key>`. */
export const BUILDS = "builds";
const repoValue = (key: string) => `repo:${key}`;
const TABS: SetupTab[] = ["configure", "resolve", "deploy"];
/** Lifetime of a token generated here: 30 days. */
const TOKEN_LIFETIME = 30 * 24 * 3600;

function groupByType(repos: RepositorySummary[]) {
  const groups = new Map<string, RepositorySummary[]>();
  for (const r of [...repos].sort((a, b) => a.key.localeCompare(b.key))) {
    const list = groups.get(r.packageType) ?? [];
    list.push(r);
    groups.set(r.packageType, list);
  }
  return [...groups.entries()].sort(([a], [b]) => a.localeCompare(b));
}

function SnippetTab({ content, hint }: { content: TabContent; hint?: string }) {
  const { t } = useI18n();
  if (content.gap) {
    return <p className="py-3 text-sm text-muted-foreground">{t(`setmeup.gap.${content.gap}` as MessageKey)}</p>;
  }
  return (
    <div className="flex flex-col gap-3 py-3">
      {hint ? <p className="text-xs text-muted-foreground">{hint}</p> : null}
      {content.snippets.map((s, i) => (
        <CodeBlock key={`${s.label}-${i}`} language={s.label} code={s.code} wrap />
      ))}
    </div>
  );
}

/**
 * "Set me up" wizard: pick a repository (or build-info upload), then copy the
 * client configuration from the Configure, Resolve and Deploy tabs. A token
 * can be generated and put into the snippets.
 */
export function SetMeUpDialog({ initial, onClose }: { initial?: string; onClose: () => void }) {
  const { t, locale } = useI18n();
  const id = useId();
  const [project] = useProjectScope();
  const [target, setTarget] = useState(initial === BUILDS ? BUILDS : initial ? repoValue(initial) : "");
  const [insertToken, setInsertToken] = useState(false);
  const [token, setToken] = useState<CreateTokenResponse>();

  const me = useQuery(queries.me());
  const repos = useQuery(queries.repositories());
  const sysConf = useQuery(queries.systemConfiguration());
  const repoKey = target.startsWith("repo:") ? target.slice(5) : undefined;
  const config = useQuery({ ...queries.repository(repoKey ?? ""), enabled: !!repoKey });
  const family = config.data ? familyOf(config.data.packageType) : undefined;
  const npmAuth = useQuery({ ...queries.npmAuth(), enabled: family === "npm" });

  const configuredBase = parseBaseUrl(sysConf.data);
  const baseUrl = configuredBase ?? window.location.origin;
  const user = me.data?.username ?? "<user>";
  const tokenValue = insertToken ? token?.access_token : undefined;

  const create = useMutation({
    mutationFn: () =>
      access.createToken({
        description: t("setmeup.token.description", { target: repoKey ?? t("setmeup.builds") }),
        expires_in: TOKEN_LIFETIME,
        scope: "applied-permissions/user",
      }),
    onSuccess: setToken,
  });

  const groups = useMemo(() => groupByType(repos.data?.items ?? []), [repos.data]);
  const known = !repoKey || (repos.data?.items ?? []).some((r) => r.key === repoKey);

  const tabs = useMemo((): Record<SetupTab, TabContent> | undefined => {
    if (target === BUILDS) return buildSnippets({ baseUrl, user, token: tokenValue, project });
    if (!config.data) return undefined;
    return repoSnippets({
      baseUrl,
      repo: config.data.key,
      packageType: config.data.packageType,
      rclass: config.data.rclass,
      repoUrl: repoUrlFor(config.data, baseUrl),
      user,
      token: tokenValue,
      deployRepo: config.data.defaultDeploymentRepo,
      npmAuth: npmAuth.data,
      dockerConnector: dockerConnectorOf(config.data),
    });
  }, [target, baseUrl, user, tokenValue, project, config.data, npmAuth.data]);

  const repoUrl = config.data ? repoUrlFor(config.data, baseUrl) : undefined;
  const deployTo = config.data?.rclass === "virtual" ? config.data.defaultDeploymentRepo : repoKey;

  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t("setmeup.title")}</DialogTitle>
          <DialogDescription>{t("setmeup.hint")}</DialogDescription>
        </DialogHeader>

        <Field>
          <FieldLabel htmlFor={`${id}-target`}>{t("setmeup.target")}</FieldLabel>
          {/* Not the library Combobox: its popup portals outside the modal dialog (see UI-GAPS.md). */}
          <NativeSelect
            id={`${id}-target`}
            value={target}
            className="w-full"
            aria-describedby={`${id}-target-hint`}
            onChange={(e) => setTarget(e.target.value)}
          >
            <NativeSelectOption value="">{t("setmeup.choose")}</NativeSelectOption>
            <NativeSelectOption value={BUILDS}>
              {project ? t("setmeup.buildsInProject", { project }) : t("setmeup.builds")}
            </NativeSelectOption>
            {!known && repoKey ? <NativeSelectOption value={repoValue(repoKey)}>{repoKey}</NativeSelectOption> : null}
            {groups.map(([type, list]) => (
              <NativeSelectOptGroup key={type} label={type}>
                {list.map((r) => (
                  <NativeSelectOption key={r.key} value={repoValue(r.key)}>
                    {r.key}
                  </NativeSelectOption>
                ))}
              </NativeSelectOptGroup>
            ))}
          </NativeSelect>
          <FieldDescription id={`${id}-target-hint`}>{t("setmeup.targetHint")}</FieldDescription>
        </Field>
        {repos.isPending ? <Loading /> : null}
        {repos.isError ? <ErrorState error={repos.error} onRetry={() => repos.refetch()} /> : null}
        {repos.isSuccess && repos.data.items.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("setmeup.noRepos")}</p>
        ) : null}

        <div className="flex items-start gap-2">
          <Switch
            id={`${id}-token`}
            checked={insertToken}
            aria-describedby={`${id}-token-hint`}
            onCheckedChange={(on) => {
              setInsertToken(on);
              if (on && !token && !create.isPending) create.mutate();
            }}
          />
          <div className="flex flex-col gap-0.5">
            <Label htmlFor={`${id}-token`}>{t("setmeup.token")}</Label>
            <p id={`${id}-token-hint`} className="text-xs text-muted-foreground">
              {t("setmeup.tokenHint")}
            </p>
          </div>
        </div>
        <div role="status" className="text-sm">
          {insertToken && create.isPending ? t("setmeup.token.creating") : null}
          {insertToken && token
            ? t("setmeup.token.created", {
                id: token.token_id,
                hours: Math.round((token.expires_in ?? TOKEN_LIFETIME) / 3600),
              })
            : null}
        </div>
        {insertToken && create.isError ? (
          <ErrorState error={create.error} onRetry={() => create.mutate()} />
        ) : null}

        {!sysConf.isPending && !configuredBase ? (
          <Alert>
            <AlertDescription>{t("setmeup.baseFallback", { url: baseUrl })}</AlertDescription>
          </Alert>
        ) : null}

        {!target ? (
          <p className="flex items-center gap-2 py-4 text-sm text-muted-foreground">
            <Wrench aria-hidden="true" className="size-4" />
            {t("setmeup.empty")}
          </p>
        ) : repoKey && config.isPending ? (
          <Loading />
        ) : repoKey && config.isError ? (
          <ErrorState error={config.error} onRetry={() => config.refetch()} />
        ) : dockerUnrouted(config.data) ? (
          <p role="status">{locale === "nl" ? "Geen bereikbaar Docker-adres ingesteld. Activeer het repositorypad in Geavanceerd." : "No Docker address is configured. Enable path access under Advanced."}</p>
        ) : tabs ? (
          <>
            {config.data?.rclass === "federated" && repoUrl ? (
              <p className="text-sm text-muted-foreground">{t("setmeup.federated", { url: repoUrl })}</p>
            ) : null}
            <Tabs key={target} defaultValue="configure">
              <TabsList variant="line" aria-label={t("setmeup.tabs")}>
                {TABS.filter((tab) => !(target === BUILDS && tab === "resolve")).map((tab) => (
                  <TabsTrigger key={tab} value={tab}>
                    {t(target === BUILDS && tab === "deploy" ? "setmeup.tab.upload" : (`setmeup.tab.${tab}` as MessageKey))}
                  </TabsTrigger>
                ))}
              </TabsList>
              <TabsContent value="configure">
                <SnippetTab content={tabs.configure} hint={t("setmeup.hint.configure")} />
                {family === "npm" && npmAuth.isPending ? <Loading /> : null}
                {family === "npm" && npmAuth.isError ? (
                  <ErrorState error={npmAuth.error} onRetry={() => npmAuth.refetch()} />
                ) : null}
              </TabsContent>
              {target !== BUILDS ? (
                <TabsContent value="resolve">
                  <SnippetTab content={tabs.resolve} hint={t("setmeup.hint.resolve", { repo: repoKey ?? "" })} />
                </TabsContent>
              ) : null}
              <TabsContent value="deploy">
                <SnippetTab
                  content={tabs.deploy}
                  hint={target === BUILDS ? t("setmeup.hint.upload") : t("setmeup.hint.deploy", { repo: deployTo ?? "" })}
                />
              </TabsContent>
            </Tabs>
          </>
        ) : null}
      </DialogContent>
    </Dialog>
  );
}

/** Button that opens the wizard for one repository (details pane of the artifact browser). */
export function SetMeUpButton({ repo }: { repo: string }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button type="button" size="sm" variant="outline" onClick={() => setOpen(true)}>
        <Wrench aria-hidden="true" />
        {t("setmeup.open")}
      </Button>
      {open ? <SetMeUpDialog initial={repo} onClose={() => setOpen(false)} /> : null}
    </>
  );
}
