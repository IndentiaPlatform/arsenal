/**
 * `/admin/webhooks/new` and `/admin/webhooks/:key` (task 9.2): the webhook
 * editor. Predefined or Custom; target, proxy, secret or secrets and headers;
 * event domain and types; filters (repositories, builds or release bundles,
 * include/exclude patterns); payload for custom. **Test** sends a dummy
 * payload with the current settings; Create/Save go back to the list. A new
 * webhook in a project scope belongs to that project.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Bell, Braces, Filter, Plus, Send, Settings2, Trash2 } from "lucide-react";
import { useMemo, useState, type FormEvent, type ReactNode } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Textarea } from "@indentia/ui/primitives/textarea";
import { ToggleGroup, ToggleGroupItem } from "@indentia/ui/primitives/toggle-group";
import { webhooks, type WebhookHeader, type WebhookSubscription, type WebhookTestResult } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { NameChipsField } from "../components/NameChipsField";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField, TextField } from "../repositories/fields";
import { message, StatusLine } from "../settings/shared";
import {
  canTest,
  criteriaOf,
  DOMAIN_IDS,
  DOMAINS,
  draftOf,
  draftProblems,
  emptyDraft,
  eventLabel,
  METHODS,
  toggleEvent,
  toSubscription,
  withDomain,
  type DraftField,
  type DraftProblem,
  type SecretRow,
  type WebhookDomain,
  type WebhookDraft,
  type WebhookKind,
} from "./model";
import { webhookKeys, webhookList, webhookOne } from "./queries";

export function WebhookEditorPage() {
  const { key } = useParams();
  const { t } = useI18n();
  const [project] = useProjectScope();
  const one = useQuery({ ...webhookOne(key ?? ""), enabled: !!key });
  const list = useQuery({ ...webhookList(), enabled: !key });
  const back = withScope("/admin/webhooks", project);

  const heading = <PageHeading title={key ? t("webhooks.edit.title", { name: key }) : t("webhooks.new.title")} description={t("webhooks.editor.description")} />;
  if (key ? one.isPending : list.isPending)
    return (
      <section className="flex flex-col gap-6">
        {heading}
        <Loading />
      </section>
    );
  const failed = key ? one : list;
  if (failed.isError)
    return (
      <section className="flex flex-col gap-6">
        {heading}
        <ErrorState error={failed.error} onRetry={() => void failed.refetch()} />
        <Button asChild variant="outline" className="w-fit">
          <Link to={back}>{t("webhooks.backToList")}</Link>
        </Button>
      </section>
    );
  return (
    <section className="flex flex-col gap-6">
      {heading}
      <WebhookForm
        key={key ?? "new"}
        stored={key ? one.data : undefined}
        existing={key ? [] : (list.data ?? []).map((s) => s.key)}
        project={key ? one.data?.project_key || undefined : project}
        back={back}
      />
    </section>
  );
}

const PROBLEM_KEYS: Record<DraftField, Partial<Record<DraftProblem, MessageKey>>> = {
  key: { required: "webhooks.err.key.required", invalid: "webhooks.err.key.invalid", taken: "webhooks.err.key.taken" },
  url: { required: "webhooks.err.url.required", invalid: "webhooks.err.url.invalid" },
  proxy: { invalid: "webhooks.err.proxy" },
  events: { required: "webhooks.err.events" },
  criteria: { required: "webhooks.err.criteria" },
  headers: { invalid: "webhooks.err.headers.invalid", duplicate: "webhooks.err.headers.duplicate" },
  secrets: { invalid: "webhooks.err.secrets.invalid", duplicate: "webhooks.err.secrets.duplicate" },
};

function WebhookForm({ stored, existing, project, back }: { stored?: WebhookSubscription; existing: string[]; project?: string; back: string }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const client = useQueryClient();
  const editing = !!stored;
  const [draft, setDraft] = useState<WebhookDraft>(() => (stored ? draftOf(stored) : emptyDraft()));
  const [tried, setTried] = useState(false);
  const [testResult, setTestResult] = useState<{ ok: boolean; text: string }>();
  const [status, setStatus] = useState("");
  const set = (patch: Partial<WebhookDraft>) => setDraft((d) => ({ ...d, ...patch }));
  const problems = useMemo(() => draftProblems(draft, existing), [draft, existing]);
  const valid = Object.keys(problems).length === 0;
  // Name and URL are checked as soon as they hold text; the rest after a first Save.
  const err = (f: DraftField) => {
    const p = problems[f];
    if (!p) return undefined;
    const shown = tried || (f === "key" && draft.key.trim() !== "") || (f === "url" && draft.url.trim() !== "") || f === "headers" || f === "secrets" || f === "proxy";
    const k = PROBLEM_KEYS[f][p];
    return shown && k ? t(k) : undefined;
  };

  const save = useMutation({
    mutationFn: async () => {
      const body = toSubscription(draft, stored, project);
      if (editing) await webhooks.update(stored.key, body);
      else await webhooks.create(body);
      return body.key;
    },
    onSuccess: async (name) => {
      await client.invalidateQueries({ queryKey: webhookKeys.all });
      navigate(back, { state: { done: t(editing ? "webhooks.saved" : "webhooks.created", { name }) } });
    },
  });
  const test = useMutation({
    mutationFn: () => webhooks.test(toSubscription(draft, stored, project)),
    onMutate: () => setTestResult(undefined),
    onSuccess: (r: WebhookTestResult) => {
      const ok = r?.success !== false && !r?.error;
      const detail = r?.message ?? r?.error ?? "";
      setTestResult({
        ok,
        text: ok
          ? r?.status_code
            ? t("webhooks.test.ok.code", { code: r.status_code })
            : t("webhooks.test.ok")
          : detail
            ? t("webhooks.test.failed.detail", { detail })
            : t("webhooks.test.failed"),
      });
    },
    onError: (e) => setTestResult({ ok: false, text: t("webhooks.test.failed.detail", { detail: message(e) }) }),
  });

  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    setTried(true);
    if (valid && !save.isPending) save.mutate();
  };

  const criteria = criteriaOf(draft.domain);
  const custom = draft.kind === "custom";

  return (
    <form aria-label={t("webhooks.form")} noValidate onSubmit={onSubmit} className="flex flex-col gap-4">
      <FormSectionCard icon={Settings2} title={t("webhooks.section.general")} description={project ? t("webhooks.scope.project", { project }) : t("webhooks.scope.global")}>
        <div className="flex flex-col gap-4">
          <div className="flex flex-col gap-2">
            <span id="webhook-kind-label" className="text-sm font-medium">
              {t("webhooks.field.kind")}
            </span>
            <ToggleGroup
              type="single"
              variant="outline"
              aria-labelledby="webhook-kind-label"
              aria-describedby="webhook-kind-hint"
              value={draft.kind}
              disabled={editing}
              onValueChange={(v) => (v ? set({ kind: v as WebhookKind }) : null)}
              className="w-fit"
            >
              <ToggleGroupItem value="predefined">{t("webhooks.kind.predefined")}</ToggleGroupItem>
              <ToggleGroupItem value="custom">{t("webhooks.kind.custom")}</ToggleGroupItem>
            </ToggleGroup>
            <span id="webhook-kind-hint" className="text-xs text-muted-foreground">
              {t(editing ? "webhooks.field.kind.locked" : custom ? "webhooks.field.kind.custom" : "webhooks.field.kind.predefined")}
            </span>
          </div>
          <TextField
            id="webhook-key"
            label={t("webhooks.field.name")}
            value={draft.key}
            onChange={(key) => set({ key })}
            readOnly={editing}
            hint={t(editing ? "webhooks.field.name.locked" : "webhooks.field.name.hint")}
            error={editing ? undefined : err("key")}
            autoComplete="off"
          />
          <TextField id="webhook-description" label={t("webhooks.field.description")} value={draft.description} onChange={(description) => set({ description })} multiline />
          <SwitchField id="webhook-enabled" label={t("webhooks.field.enabled")} hint={t("webhooks.field.enabled.hint")} checked={draft.enabled} onChange={(enabled) => set({ enabled })} />
        </div>
      </FormSectionCard>

      <FormSectionCard icon={Send} title={t("webhooks.section.target")}>
        <div className="flex flex-col gap-4">
          <TextField id="webhook-url" label={t("webhooks.field.url")} value={draft.url} onChange={(url) => set({ url })} type="url" inputMode="url" error={err("url")} hint={t("webhooks.field.url.hint")} />
          {custom ? (
            <Field className="w-48">
              <FieldLabel htmlFor="webhook-method">{t("webhooks.field.method")}</FieldLabel>
              <NativeSelect id="webhook-method" value={draft.method} onChange={(e) => set({ method: e.target.value })}>
                {METHODS.map((m) => (
                  <NativeSelectOption key={m} value={m}>
                    {m}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>
          ) : null}
          <TextField id="webhook-proxy" label={t("webhooks.field.proxy")} value={draft.proxy} onChange={(proxy) => set({ proxy })} hint={t("webhooks.field.proxy.hint")} error={err("proxy")} />
          {custom ? (
            <SecretsEditor webhookKey={stored?.key} secrets={draft.secrets} onChange={(secrets) => set({ secrets })} error={err("secrets")} onStatus={setStatus} />
          ) : (
            <>
              <TextField
                id="webhook-secret"
                label={t("webhooks.field.secret")}
                type="password"
                autoComplete="new-password"
                value={draft.secret}
                onChange={(secret) => set({ secret })}
                hint={t(editing ? "webhooks.field.secret.keep" : "webhooks.field.secret.hint")}
              />
              <SwitchField id="webhook-signing" label={t("webhooks.field.signing")} hint={t("webhooks.field.signing.hint")} checked={draft.signing} onChange={(signing) => set({ signing })} />
            </>
          )}
          <HeadersEditor headers={draft.headers} onChange={(headers) => set({ headers })} error={err("headers")} custom={custom} />
        </div>
      </FormSectionCard>

      <FormSectionCard icon={Bell} title={t("webhooks.section.events")}>
        <div className="flex flex-col gap-4">
          <Field className="max-w-sm">
            <FieldLabel htmlFor="webhook-domain">{t("webhooks.field.domain")}</FieldLabel>
            <NativeSelect id="webhook-domain" value={draft.domain} onChange={(e) => setDraft((d) => withDomain(d, e.target.value as WebhookDomain))}>
              {DOMAIN_IDS.map((d) => (
                <NativeSelectOption key={d} value={d}>
                  {t(`webhooks.domain.${d}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Field>
          <fieldset className="flex flex-col gap-2" aria-describedby={err("events") ? "webhook-events-err" : undefined} aria-invalid={err("events") ? true : undefined}>
            <legend className="mb-1 text-sm font-medium">{t("webhooks.field.events")}</legend>
            <div className="flex flex-wrap gap-x-6 gap-y-2">
              {DOMAINS[draft.domain].events.map((ev) => (
                <label key={ev} className="flex items-center gap-2 text-sm">
                  <Checkbox checked={draft.events.includes(ev)} onCheckedChange={(on) => set({ events: toggleEvent(draft.events, ev, on === true) })} />
                  {t(`webhooks.event.${eventLabel(ev)}` as MessageKey)}
                </label>
              ))}
            </div>
            {err("events") ? (
              <FieldError id="webhook-events-err">{err("events")}</FieldError>
            ) : null}
          </fieldset>
        </div>
      </FormSectionCard>

      <FormSectionCard icon={Filter} title={t("webhooks.section.filters")} description={t(`webhooks.filters.${criteria}`)}>
        {criteria === "none" ? (
          <p className="text-sm text-muted-foreground">{t("webhooks.filters.noneHint")}</p>
        ) : (
          <div className="flex flex-col gap-4">
            {criteria === "repositories" ? (
              <>
                <SwitchField id="webhook-any-local" label={t("webhooks.field.anyLocal")} checked={draft.anyLocal} onChange={(anyLocal) => set({ anyLocal })} />
                <SwitchField id="webhook-any-remote" label={t("webhooks.field.anyRemote")} checked={draft.anyRemote} onChange={(anyRemote) => set({ anyRemote })} />
                <SwitchField id="webhook-any-federated" label={t("webhooks.field.anyFederated")} checked={draft.anyFederated} onChange={(anyFederated) => set({ anyFederated })} />
                <NameChipsField
                  id="webhook-repos"
                  label={t("webhooks.field.repos")}
                  names={draft.repoKeys}
                  onChange={(repoKeys) => set({ repoKeys })}
                  noneText={t("webhooks.field.repos.none")}
                  addLabel={t("webhooks.field.repos.add")}
                  removeLabel={(name) => t("webhooks.field.repos.remove", { name })}
                  hint={t("webhooks.field.repos.hint")}
                  invalid={err("criteria")}
                />
              </>
            ) : (
              <>
                <SwitchField
                  id="webhook-any"
                  label={t(criteria === "builds" ? "webhooks.field.anyBuild" : "webhooks.field.anyBundle")}
                  checked={criteria === "builds" ? draft.anyBuild : draft.anyBundle}
                  onChange={(on) => set(criteria === "builds" ? { anyBuild: on } : { anyBundle: on })}
                />
                {(criteria === "builds" ? draft.anyBuild : draft.anyBundle) ? null : (
                  <NameChipsField
                    id="webhook-selected"
                    label={t(criteria === "builds" ? "webhooks.field.builds" : "webhooks.field.bundles")}
                    names={criteria === "builds" ? draft.builds : draft.bundles}
                    onChange={(names) => set(criteria === "builds" ? { builds: names } : { bundles: names })}
                    noneText={t("webhooks.field.selected.none")}
                    addLabel={t("webhooks.field.selected.add")}
                    removeLabel={(name) => t("webhooks.field.selected.remove", { name })}
                    hint={t("webhooks.field.selected.hint")}
                    invalid={err("criteria")}
                  />
                )}
              </>
            )}
            <NameChipsField
              id="webhook-include"
              label={t("webhooks.field.include")}
              names={draft.include}
              onChange={(include) => set({ include })}
              noneText={t("webhooks.field.patterns.none")}
              addLabel={t("webhooks.field.include.add")}
              removeLabel={(name) => t("webhooks.field.patterns.remove", { name })}
              hint={t("webhooks.field.patterns.hint")}
              tags
            />
            <NameChipsField
              id="webhook-exclude"
              label={t("webhooks.field.exclude")}
              names={draft.exclude}
              onChange={(exclude) => set({ exclude })}
              noneText={t("webhooks.field.patterns.none")}
              addLabel={t("webhooks.field.exclude.add")}
              removeLabel={(name) => t("webhooks.field.patterns.remove", { name })}
              hint={t("webhooks.field.patterns.hint")}
              tags
            />
          </div>
        )}
      </FormSectionCard>

      {custom ? (
        <FormSectionCard icon={Braces} title={t("webhooks.section.payload")} description={t("webhooks.field.payload.hint")}>
          <Field>
            <FieldLabel htmlFor="webhook-payload">{t("webhooks.field.payload")}</FieldLabel>
            <Textarea id="webhook-payload" className="min-h-32 font-mono text-xs" spellCheck={false} value={draft.payload} onChange={(e) => set({ payload: e.target.value })} />
          </Field>
        </FormSectionCard>
      ) : null}

      <StatusLine text={status} />
      <div aria-live="polite">
        {testResult ? (
          testResult.ok ? (
            <Alert role="note">
              <AlertTitle>{t("webhooks.test.title")}</AlertTitle>
              <AlertDescription>{testResult.text}</AlertDescription>
            </Alert>
          ) : (
            <Alert variant="destructive" role="alert">
              <AlertTitle>{t("webhooks.test.title")}</AlertTitle>
              <AlertDescription>{testResult.text}</AlertDescription>
            </Alert>
          )
        ) : null}
      </div>
      {save.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertTitle>{t(editing ? "webhooks.save.failed" : "webhooks.create.failed")}</AlertTitle>
          <AlertDescription>{message(save.error)}</AlertDescription>
        </Alert>
      ) : null}
      {tried && !valid ? (
        <p className="text-sm text-destructive" role="alert">
          {t("webhooks.fix", { count: Object.keys(problems).length })}
        </p>
      ) : null}
      <div className="sticky bottom-0 flex flex-wrap justify-end gap-2 border-t bg-background py-3">
        <Button type="button" variant="outline" disabled={!canTest(problems) || test.isPending} onClick={() => test.mutate()}>
          <Send aria-hidden="true" />
          {test.isPending ? t("webhooks.test.running") : t("webhooks.test")}
        </Button>
        <Button asChild variant="ghost">
          <Link to={back}>{t("common.cancel")}</Link>
        </Button>
        <Button type="submit" disabled={save.isPending}>
          {save.isPending ? t("webhooks.saving") : t(editing ? "webhooks.save" : "webhooks.create")}
        </Button>
      </div>
    </form>
  );
}

function HeadersEditor({ headers, onChange, error, custom }: { headers: WebhookHeader[]; onChange: (h: WebhookHeader[]) => void; error?: string; custom: boolean }) {
  const { t } = useI18n();
  const update = (i: number, patch: Partial<WebhookHeader>) => onChange(headers.map((h, j) => (j === i ? { ...h, ...patch } : h)));
  return (
    <Group title={t(custom ? "webhooks.field.httpHeaders" : "webhooks.field.headers")} hint={t("webhooks.field.headers.hint")} error={error} errorId="webhook-headers-err">
      {headers.length ? (
        <ol className="flex flex-col gap-2">
          {headers.map((h, i) => (
            <li key={i} className="flex items-center gap-2">
              <Input aria-label={t("webhooks.header.name", { n: i + 1 })} value={h.name} onChange={(e) => update(i, { name: e.target.value })} className="font-mono" aria-invalid={error ? true : undefined} aria-describedby={error ? "webhook-headers-err" : undefined} />
              <Input aria-label={t("webhooks.header.value", { n: i + 1 })} value={h.value} onChange={(e) => update(i, { value: e.target.value })} className="font-mono" />
              <Button type="button" variant="ghost" size="icon" aria-label={t("webhooks.header.remove", { n: i + 1 })} onClick={() => onChange(headers.filter((_, j) => j !== i))}>
                <Trash2 aria-hidden="true" />
              </Button>
            </li>
          ))}
        </ol>
      ) : (
        <p className="text-sm text-muted-foreground">{t("webhooks.header.none")}</p>
      )}
      <Button type="button" variant="outline" size="sm" className="w-fit" onClick={() => onChange([...headers, { name: "", value: "" }])}>
        <Plus aria-hidden="true" />
        {t("webhooks.header.add")}
      </Button>
    </Group>
  );
}

function SecretsEditor({
  webhookKey,
  secrets,
  onChange,
  error,
  onStatus,
}: {
  webhookKey?: string;
  secrets: SecretRow[];
  onChange: (s: SecretRow[]) => void;
  error?: string;
  onStatus: (s: string) => void;
}) {
  const { t } = useI18n();
  const update = (i: number, patch: Partial<SecretRow>) => onChange(secrets.map((s, j) => (j === i ? { ...s, ...patch } : s)));
  return (
    <Group title={t("webhooks.field.secrets")} hint={t("webhooks.field.secrets.hint")} error={error} errorId="webhook-secrets-err">
      {secrets.length ? (
        <ol className="flex flex-col gap-2">
          {secrets.map((s, i) =>
            s.stored && webhookKey ? (
              <StoredSecret key={`stored-${s.name}`} webhookKey={webhookKey} name={s.name} onRemove={() => onChange(secrets.filter((_, j) => j !== i))} onStatus={onStatus} />
            ) : (
              <li key={i} className="flex items-center gap-2">
                <Input aria-label={t("webhooks.secret.name", { n: i + 1 })} value={s.name} onChange={(e) => update(i, { name: e.target.value })} className="font-mono" aria-invalid={error ? true : undefined} aria-describedby={error ? "webhook-secrets-err" : undefined} />
                <Input aria-label={t("webhooks.secret.value", { n: i + 1 })} type="password" autoComplete="new-password" value={s.value} onChange={(e) => update(i, { value: e.target.value })} />
                <Button type="button" variant="ghost" size="icon" aria-label={t("webhooks.secret.remove", { name: s.name || String(i + 1) })} onClick={() => onChange(secrets.filter((_, j) => j !== i))}>
                  <Trash2 aria-hidden="true" />
                </Button>
              </li>
            ),
          )}
        </ol>
      ) : (
        <p className="text-sm text-muted-foreground">{t("webhooks.secret.none")}</p>
      )}
      <Button type="button" variant="outline" size="sm" className="w-fit" onClick={() => onChange([...secrets, { name: "", value: "", stored: false }])}>
        <Plus aria-hidden="true" />
        {t("webhooks.secret.add")}
      </Button>
    </Group>
  );
}

/** A secret already on the server: its value is never shown; Replace value sends the new one with its own call. */
function StoredSecret({ webhookKey, name, onRemove, onStatus }: { webhookKey: string; name: string; onRemove: () => void; onStatus: (s: string) => void }) {
  const { t } = useI18n();
  const [replacing, setReplacing] = useState(false);
  const [value, setValue] = useState("");
  const replace = useMutation({
    mutationFn: () => webhooks.setSecret(webhookKey, name, value),
    onSuccess: () => {
      onStatus(t("webhooks.secret.replaced", { name }));
      setReplacing(false);
      setValue("");
    },
  });
  const id = `webhook-secret-${name}`;
  return (
    <li className="flex flex-col gap-2 rounded-md border p-2">
      <div className="flex items-center gap-2">
        <span className="font-mono text-sm">{name}</span>
        <span className="text-xs text-muted-foreground">{t("webhooks.secret.stored")}</span>
        <span className="ml-auto flex gap-1">
          {!replacing ? (
            <Button type="button" variant="outline" size="sm" onClick={() => setReplacing(true)} aria-label={t("webhooks.secret.replace.of", { name })}>
              {t("webhooks.secret.replace")}
            </Button>
          ) : null}
          <Button type="button" variant="ghost" size="icon" aria-label={t("webhooks.secret.remove", { name })} onClick={onRemove}>
            <Trash2 aria-hidden="true" />
          </Button>
        </span>
      </div>
      {replacing ? (
        <div className="flex flex-wrap items-end gap-2">
          <Field className="min-w-48 flex-1">
            <FieldLabel htmlFor={id}>{t("webhooks.secret.newValue", { name })}</FieldLabel>
            <Input id={id} type="password" autoComplete="new-password" autoFocus value={value} onChange={(e) => setValue(e.target.value)} />
          </Field>
          <Button type="button" size="sm" disabled={!value || replace.isPending} onClick={() => replace.mutate()}>
            {t("webhooks.secret.saveValue")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            onClick={() => {
              setReplacing(false);
              setValue("");
              replace.reset();
            }}
          >
            {t("common.cancel")}
          </Button>
          {replace.isError ? (
            <p role="alert" className="w-full text-sm text-destructive">
              {message(replace.error)}
            </p>
          ) : null}
        </div>
      ) : null}
    </li>
  );
}

function Group({ title, hint, error, errorId, children }: { title: string; hint: string; error?: string; errorId: string; children: ReactNode }) {
  return (
    <fieldset className="flex flex-col gap-2">
      <legend className="mb-1 text-sm font-medium">{title}</legend>
      <FieldDescription>{hint}</FieldDescription>
      {children}
      {error ? <FieldError id={errorId}>{error}</FieldError> : null}
    </fieldset>
  );
}
