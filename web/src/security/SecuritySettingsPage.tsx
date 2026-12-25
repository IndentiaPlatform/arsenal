/**
 * `/admin/settings/security` (task 5.7): the site-wide security switches and
 * the user lock policy (read only), the password policy (PATCH) and the
 * password expiration policy (PUT).
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CalendarClock, KeyRound, Lock, ShieldCheck } from "lucide-react";
import { useId, useState, type FormEvent, type ReactNode } from "react";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { StatusBadge, type StatusBadgeVariant } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { queries, securitySettings, type PasswordExpirationPolicy, type PasswordPolicy } from "../api";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField } from "../repositories/fields";
import { message, StatusLine } from "../settings/shared";
import {
  expirationBody,
  expirationChanged,
  expirationDraft,
  expirationProblem,
  MAX_EXPIRY_DAYS,
  MAX_PASSWORD_LENGTH,
  POLICY_FIELDS,
  policyDraft,
  policyPatch,
  policyProblems,
  readBasicAuthentication,
  readSystemSecurity,
  type ExpirationDraft,
  type PolicyDraft,
  type PolicyField,
} from "./model";

export function SecuritySettingsPage() {
  const { t } = useI18n();
  // Kept here: the forms remount after a save, and the result lines must survive that.
  const [policyDone, setPolicyDone] = useState("");
  const [expiryDone, setExpiryDone] = useState("");
  // Each form is offered only when this server routes its save call (api/served.ts).
  const canPolicy = served("PATCH /access/api/v1/config/security/password_policy");
  const canExpiry = served("PUT /artifactory/api/security/configuration/passwordExpirationPolicy");
  const policy = useQuery({ ...queries.passwordPolicy(), enabled: canPolicy });
  const expiry = useQuery({ ...queries.passwordExpirationPolicy(), staleTime: 0, enabled: canExpiry });

  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("secset.title")} description={t("secset.description")} />
      <General />
      {canPolicy ? (
        <FormBlock query={policy}>
          {(stored) => <PolicyForm key={JSON.stringify(stored)} stored={stored} done={policyDone} setDone={setPolicyDone} />}
        </FormBlock>
      ) : null}
      {canExpiry ? (
        <FormBlock query={expiry}>
          {(stored) => <ExpirationForm key={JSON.stringify(stored)} stored={stored} done={expiryDone} setDone={setExpiryDone} />}
        </FormBlock>
      ) : null}
      <LockPolicy />
    </section>
  );
}

type Q<T> = { isPending: boolean; isError: boolean; error: unknown; data?: T; refetch: () => unknown };

/** Loading and error-with-retry around a form that needs the stored value. */
function FormBlock<T>({ query, children }: { query: Q<T>; children: (data: T) => ReactNode }) {
  if (query.isPending) return <Loading />;
  if (query.isError || query.data === undefined) return <ErrorState error={query.error} onRetry={() => void query.refetch()} />;
  return <>{children(query.data)}</>;
}

/** One read-only setting: a label and an on/off (or other) badge. */
function Setting({ label, hint, value }: { label: string; hint?: string; value: ReactNode }) {
  return (
    <div className="flex items-start justify-between gap-4 py-1">
      <dt className="flex flex-col gap-0.5">
        <span className="text-sm font-medium">{label}</span>
        {hint ? <span className="text-xs text-muted-foreground">{hint}</span> : null}
      </dt>
      <dd>{value}</dd>
    </div>
  );
}

function OnOff({ value }: { value: boolean | undefined }) {
  const { t } = useI18n();
  if (value === undefined) return <StatusBadge variant="pending" textCase="normal">{t("secset.unknown")}</StatusBadge>;
  return (
    <StatusBadge variant={value ? "success" : "neutral"} textCase="normal">
      {value ? t("secset.on") : t("secset.off")}
    </StatusBadge>
  );
}

const ENCRYPTION: Record<string, { key: MessageKey; variant: StatusBadgeVariant }> = {
  SUPPORTED: { key: "secset.encryption.supported", variant: "info" },
  REQUIRED: { key: "secset.encryption.required", variant: "success" },
  UNSUPPORTED: { key: "secset.encryption.unsupported", variant: "warning" },
};

function General() {
  const { t } = useI18n();
  const id = useId();
  // The security descriptor; without it the card shows only basic authentication.
  const hasSystem = served("GET /artifactory/api/system/security");
  const system = useQuery({ ...queries.systemSecurity(), enabled: hasSystem });
  const basic = useQuery(queries.basicAuthentication());
  const sec = system.data === undefined ? undefined : readSystemSecurity(system.data);
  const empty = sec !== undefined && Object.keys(sec).length === 0;
  const enc = sec?.encryptionPolicy ? ENCRYPTION[sec.encryptionPolicy] : undefined;

  let body;
  if (!hasSystem) body = null;
  else if (system.isPending) body = <Loading />;
  else if (system.isError) body = <ErrorState error={system.error} onRetry={() => void system.refetch()} />;
  else if (!sec) body = <ErrorState error={t("secset.general.unreadable")} onRetry={() => void system.refetch()} />;
  else if (empty) body = <p className="text-sm text-muted-foreground">{t("secset.general.empty")}</p>;
  else
    body = (
      <dl className="flex flex-col gap-1">
        <Setting label={t("secset.anonymous")} hint={t("secset.anonymous.hint")} value={<OnOff value={sec.anonymousAccess} />} />
        <Setting label={t("secset.hide")} hint={t("secset.hide.hint")} value={<OnOff value={sec.hideUnauthorized} />} />
        <Setting label={t("secset.buildRead")} hint={t("secset.buildRead.hint")} value={<OnOff value={sec.buildBasicRead} />} />
        <Setting
          label={t("secset.encryption")}
          hint={t("secset.encryption.hint")}
          value={
            enc ? (
              <StatusBadge variant={enc.variant} textCase="normal">
                {t(enc.key)}
              </StatusBadge>
            ) : (
              <OnOff value={undefined} />
            )
          }
        />
      </dl>
    );

  return (
    <section aria-labelledby={`${id}-h`} className="flex flex-col gap-4">
      <h2 id={`${id}-h`} className="text-lg font-semibold">
        {t("secset.general")}
      </h2>
      <FormSectionCard icon={ShieldCheck} title={t("secset.general.card")} description={t("secset.general.readOnly")}>
        {body}
        <dl className={hasSystem ? "mt-2 border-t pt-2" : undefined}>
          <Setting
            label={t("secset.basicAuth")}
            hint={t("secset.basicAuth.hint")}
            value={
              basic.isPending ? (
                <span className="text-xs text-muted-foreground">{t("common.loading")}</span>
              ) : basic.isError ? (
                <Button type="button" variant="outline" size="sm" onClick={() => void basic.refetch()}>
                  {t("secset.basicAuth.retry")}
                </Button>
              ) : (
                <OnOff value={readBasicAuthentication(basic.data)} />
              )
            }
          />
        </dl>
      </FormSectionCard>
    </section>
  );
}

type Done = { done: string; setDone: (s: string) => void };

const POLICY_LABELS: Record<PolicyField, MessageKey> = {
  length: "secset.policy.length",
  uppercase: "secset.policy.uppercase",
  lowercase: "secset.policy.lowercase",
  digit: "secset.policy.digit",
  special_char: "secset.policy.special",
};

/** Save bar shared by both forms: unsaved note, discard and save. */
function SaveBar({ changed, pending, onDiscard, label }: { changed: boolean; pending: boolean; onDiscard: () => void; label: string }) {
  const { t } = useI18n();
  return (
    <div className="flex items-center justify-end gap-2">
      {changed ? <span className="text-sm text-muted-foreground">{t("settings.unsaved")}</span> : null}
      <Button type="button" variant="ghost" disabled={!changed || pending} onClick={onDiscard}>
        {t("settings.discard")}
      </Button>
      <Button type="submit" disabled={!changed || pending}>
        {label}
      </Button>
    </div>
  );
}

function Outcome({ pending, done, error }: { pending: boolean; done: string; error: unknown }) {
  const { t } = useI18n();
  return (
    <>
      <StatusLine text={pending ? t("settings.saving") : done} />
      {error ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(error)}</AlertDescription>
        </Alert>
      ) : null}
    </>
  );
}

function PolicyForm({ stored, done, setDone }: { stored: PasswordPolicy } & Done) {
  const { t } = useI18n();
  const id = useId();
  const client = useQueryClient();
  const [draft, setDraft] = useState<PolicyDraft>(() => policyDraft(stored));
  const [touched, setTouched] = useState(false);
  const problems = policyProblems(draft);
  const patch = policyPatch(stored, draft);
  const changed = JSON.stringify(draft) !== JSON.stringify(policyDraft(stored));
  const save = useMutation({
    mutationFn: (body: PasswordPolicy) => securitySettings.patchPasswordPolicy(body),
    onSuccess: async () => {
      setDone(t("secset.policy.saved"));
      await client.invalidateQueries({ queryKey: queries.keys.passwordPolicy });
    },
  });
  const notSet = POLICY_FIELDS.every((f) => stored[f] === undefined);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (Object.keys(problems).length > 0 || save.isPending) return;
    if (!patch) {
      setDone(t("secset.nothingChanged"));
      return;
    }
    save.mutate(patch);
  };

  return (
    <form noValidate aria-labelledby={`${id}-h`} className="flex flex-col gap-4" onSubmit={submit}>
      <h2 id={`${id}-h`} className="text-lg font-semibold">
        {t("secset.policy")}
      </h2>
      <FormSectionCard icon={KeyRound} title={t("secset.policy.card")} description={t("secset.policy.description")}>
        {notSet ? <p className="mb-2 text-sm text-muted-foreground">{t("secset.policy.notSet")}</p> : null}
        <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-5">
          {POLICY_FIELDS.map((f) => {
            const problem = touched || draft[f] !== policyDraft(stored)[f] ? problems[f] : undefined;
            const fid = `${id}-${f}`;
            return (
              <Field key={f} data-invalid={problem ? true : undefined}>
                <FieldLabel htmlFor={fid}>{t(POLICY_LABELS[f])}</FieldLabel>
                <Input
                  id={fid}
                  inputMode="numeric"
                  value={draft[f]}
                  aria-invalid={problem ? true : undefined}
                  aria-describedby={problem ? `${fid}-err` : `${fid}-hint`}
                  onChange={(e) => {
                    setDone("");
                    setDraft((d) => ({ ...d, [f]: e.target.value }));
                  }}
                />
                {problem ? (
                  <FieldError id={`${fid}-err`}>{t(`secset.policy.problem.${problem}`, { max: MAX_PASSWORD_LENGTH })}</FieldError>
                ) : (
                  <FieldDescription id={`${fid}-hint`}>{t(f === "length" ? "secset.policy.length.hint" : "secset.policy.class.hint")}</FieldDescription>
                )}
              </Field>
            );
          })}
        </div>
      </FormSectionCard>
      <Outcome pending={save.isPending} done={done} error={save.isError ? save.error : undefined} />
      <SaveBar
        changed={changed}
        pending={save.isPending}
        label={t("secset.policy.save")}
        onDiscard={() => {
          setTouched(false);
          setDraft(policyDraft(stored));
        }}
      />
    </form>
  );
}

function ExpirationForm({ stored, done, setDone }: { stored: PasswordExpirationPolicy } & Done) {
  const { t } = useI18n();
  const id = useId();
  const client = useQueryClient();
  const [draft, setDraft] = useState<ExpirationDraft>(() => expirationDraft(stored));
  const [touched, setTouched] = useState(false);
  const problem = expirationProblem(draft);
  const shown = touched || draft.days !== expirationDraft(stored).days ? problem : undefined;
  const changed = expirationChanged(stored, draft);
  const save = useMutation({
    mutationFn: (body: PasswordExpirationPolicy) => securitySettings.putPasswordExpirationPolicy(body),
    onSuccess: async () => {
      setDone(t("secset.expiry.saved"));
      // The profile page reads the same policy for its hint.
      await client.invalidateQueries({ queryKey: queries.keys.passwordExpirationPolicy });
    },
  });
  const edit = (next: Partial<ExpirationDraft>) => {
    setDone("");
    setDraft((d) => ({ ...d, ...next }));
  };

  return (
    <form
      noValidate
      aria-labelledby={`${id}-h`}
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        setTouched(true);
        if (problem || save.isPending) return;
        if (!changed) setDone(t("secset.nothingChanged"));
        else save.mutate(expirationBody(stored, draft));
      }}
    >
      <h2 id={`${id}-h`} className="text-lg font-semibold">
        {t("secset.expiry")}
      </h2>
      <FormSectionCard icon={CalendarClock} title={t("secset.expiry.card")} description={t("secset.expiry.description")}>
        <div className="flex flex-col gap-4">
          <SwitchField id={`${id}-enabled`} label={t("secset.expiry.enabled")} hint={t("secset.expiry.enabled.hint")} checked={draft.enabled} onChange={(v) => edit({ enabled: v })} />
          <Field data-invalid={shown ? true : undefined} className="max-w-xs">
            <FieldLabel htmlFor={`${id}-days`}>{t("secset.expiry.days")}</FieldLabel>
            <Input
              id={`${id}-days`}
              inputMode="numeric"
              value={draft.days}
              disabled={!draft.enabled}
              aria-invalid={shown ? true : undefined}
              aria-describedby={shown ? `${id}-days-err` : `${id}-days-hint`}
              onChange={(e) => edit({ days: e.target.value })}
            />
            {shown ? (
              <FieldError id={`${id}-days-err`}>{t(`secset.expiry.problem.${shown}`, { max: MAX_EXPIRY_DAYS })}</FieldError>
            ) : (
              <FieldDescription id={`${id}-days-hint`}>{t("secset.expiry.days.hint", { max: MAX_EXPIRY_DAYS })}</FieldDescription>
            )}
          </Field>
          <SwitchField id={`${id}-notify`} label={t("secset.expiry.notify")} hint={t("secset.expiry.notify.hint")} checked={draft.notify} onChange={(v) => edit({ notify: v })} />
        </div>
      </FormSectionCard>
      <Outcome pending={save.isPending} done={done} error={save.isError ? save.error : undefined} />
      <SaveBar
        changed={changed}
        pending={save.isPending}
        label={t("secset.expiry.save")}
        onDiscard={() => {
          setTouched(false);
          setDraft(expirationDraft(stored));
        }}
      />
    </form>
  );
}

function LockPolicy() {
  const { t } = useI18n();
  const id = useId();
  const lock = useQuery(queries.userLockPolicy());
  let body;
  if (lock.isPending) body = <Loading />;
  else if (lock.isError) body = <ErrorState error={lock.error} onRetry={() => void lock.refetch()} />;
  else if (lock.data.enabled === undefined && lock.data.attempts === undefined) body = <p className="text-sm text-muted-foreground">{t("secset.lock.empty")}</p>;
  else
    body = (
      <dl className="flex flex-col gap-1">
        <Setting label={t("secset.lock.enabled")} hint={t("secset.lock.enabled.hint")} value={<OnOff value={lock.data.enabled} />} />
        <Setting
          label={t("secset.lock.attempts")}
          value={
            <span className="text-sm tabular-nums">{lock.data.attempts === undefined ? t("secset.unknown") : String(lock.data.attempts)}</span>
          }
        />
        {lock.data.source === "classic" ? <p className="text-xs text-muted-foreground">{t("secset.lock.classic")}</p> : null}
      </dl>
    );
  return (
    <section aria-labelledby={`${id}-h`} className="flex flex-col gap-4">
      <h2 id={`${id}-h`} className="text-lg font-semibold">
        {t("secset.lock")}
      </h2>
      <FormSectionCard icon={Lock} title={t("secset.lock.card")} description={t("secset.lock.readOnly")}>
        {body}
      </FormSectionCard>
    </section>
  );
}
