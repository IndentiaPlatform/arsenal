/**
 * `/admin/settings/mail` (task 9.5): the outgoing mail server (on/off, host,
 * port, connection security, sign-in, sender, subject prefix and the base URL
 * used for links in messages), saved from a dirty-state bar, and **Send test
 * mail** to an address.
 *
 * Read from `GET …/system/configuration`, saved as one merge patch
 * (`PATCH …/system/configuration`, `mailServer` section) with only the
 * changed values. The test goes through the backend's own
 * `POST /api/v1/admin/smtp/test`.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { KeyRound, Mail, Send, Server } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Field, FieldDescription, FieldLabel } from "@indentia/ui/primitives/field";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { artifactory, queries, smtp } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField, TextField } from "../repositories/fields";
import {
  emailProblem,
  MAIL_PROBLEM_KEYS,
  MAIL_SECURITY,
  mailDraft,
  mailPatch,
  mailProblems,
  readMail,
  USUAL_PORT,
  type MailDraft,
  type MailField,
  type MailSecurity,
  type MailSettings,
} from "./mailModel";
import { message, SaveBar } from "./shared";
import { UnreadableConfig } from "./useConfig";

const SECURITY_KEYS: Record<MailSecurity, MessageKey> = { none: "mail.security.none", tls: "mail.security.tls", ssl: "mail.security.ssl" };

export function MailSettingsPage() {
  const { t } = useI18n();
  const config = useQuery({
    ...queries.systemConfiguration(),
    // The page edits these values: always read the current ones when it opens.
    staleTime: 0,
    select: (xml: string): MailSettings => {
      const m = readMail(xml);
      if (!m) throw new UnreadableConfig(t("settings.unreadable"));
      return m;
    },
  });
  // Kept here: the form remounts after a save, and the result line must survive that.
  const [done, setDone] = useState("");
  const [dirty, setDirty] = useState(false);

  let body;
  if (config.isPending) body = <Loading />;
  else if (config.isError) body = <ErrorState error={config.error} onRetry={() => void config.refetch()} />;
  else
    body = (
      <>
        <MailForm key={JSON.stringify(config.data)} stored={config.data} done={done} setDone={setDone} onDirty={setDirty} />
        <TestMail stored={config.data} dirty={dirty} />
      </>
    );

  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("mail.title")} description={t("mail.description")} />
      {body}
    </section>
  );
}

function MailForm({
  stored,
  done,
  setDone,
  onDirty,
}: {
  stored: MailSettings;
  done: string;
  setDone: (s: string) => void;
  onDirty: (dirty: boolean) => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const client = useQueryClient();
  const [draft, setDraft] = useState<MailDraft>(() => mailDraft(stored));
  const [tried, setTried] = useState(false);
  const problems = mailProblems(draft);
  const invalid = Object.keys(problems).length > 0;
  const dirty = JSON.stringify(draft) !== JSON.stringify(mailDraft(stored));
  // The test card below sends with the stored settings: it waits while there are changes.
  useEffect(() => onDirty(dirty), [dirty, onDirty]);

  const save = useMutation({
    mutationFn: (patch: Record<string, unknown>) => artifactory.patchConfiguration(patch),
    onSuccess: async () => {
      setDone(t("mail.saved"));
      await client.invalidateQueries({ queryKey: queries.keys.systemConfiguration });
    },
  });

  const edit = (next: (d: MailDraft) => MailDraft) => {
    setDone("");
    setDraft(next);
  };
  // Problems show as soon as a field has text, or for every field after a save attempt.
  const err = (f: MailField) => {
    const p = problems[f];
    if (!p || (p === "required" && !tried)) return undefined;
    return t(MAIL_PROBLEM_KEYS[p]);
  };
  const fid = (name: string) => `${id}-${name}`;
  const passwordHint = !draft.username.trim()
    ? stored.hasPassword
      ? t("mail.password.removed")
      : t("mail.password.needsUser")
    : stored.hasPassword
      ? t("mail.password.keep")
      : t("mail.password.none");

  return (
    <form
      noValidate
      aria-label={t("mail.title")}
      className="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        setTried(true);
        if (invalid || save.isPending) return;
        const patch = mailPatch(stored, draft);
        if (patch) save.mutate(patch);
      }}
    >
      <div className="grid gap-4 xl:grid-cols-2">
        <FormSectionCard icon={Server} title={t("mail.server")} description={t("mail.server.description")}>
          <div className="flex flex-col gap-4">
            <SwitchField
              id={fid("enabled")}
              label={t("mail.enabled")}
              hint={t("mail.enabled.hint")}
              checked={draft.enabled}
              onChange={(v) => edit((d) => ({ ...d, enabled: v }))}
            />
            <div className="grid gap-4 sm:grid-cols-[1fr_8rem]">
              <TextField
                id={fid("host")}
                label={t("mail.host")}
                hint={t("mail.host.hint")}
                value={draft.host}
                autoComplete="off"
                error={err("host")}
                onChange={(v) => edit((d) => ({ ...d, host: v }))}
              />
              <TextField
                id={fid("port")}
                label={t("mail.port")}
                value={draft.port}
                inputMode="numeric"
                error={err("port")}
                onChange={(v) => edit((d) => ({ ...d, port: v }))}
              />
            </div>
            <Field>
              <FieldLabel htmlFor={fid("security")}>{t("mail.security")}</FieldLabel>
              <NativeSelect
                id={fid("security")}
                className="w-full"
                value={draft.security}
                aria-describedby={`${fid("security")}-hint`}
                onChange={(e) => {
                  const security = e.target.value as MailSecurity;
                  // Follow the usual port of the new type while the port is still the old type's usual one.
                  edit((d) => ({ ...d, security, port: d.port.trim() === USUAL_PORT[d.security] ? USUAL_PORT[security] : d.port }));
                }}
              >
                {MAIL_SECURITY.map((s) => (
                  <NativeSelectOption key={s} value={s}>
                    {t(SECURITY_KEYS[s])}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
              <FieldDescription id={`${fid("security")}-hint`}>{t("mail.security.hint")}</FieldDescription>
            </Field>
          </div>
        </FormSectionCard>

        <FormSectionCard icon={KeyRound} title={t("mail.signin")} description={t("mail.signin.description")}>
          <div className="flex flex-col gap-4">
            <TextField
              id={fid("username")}
              label={t("mail.username")}
              value={draft.username}
              autoComplete="off"
              onChange={(v) => edit((d) => ({ ...d, username: v }))}
            />
            <TextField
              id={fid("password")}
              label={t("mail.password")}
              type="password"
              autoComplete="new-password"
              hint={passwordHint}
              value={draft.password}
              disabled={!draft.username.trim() && !draft.password}
              error={err("password")}
              onChange={(v) => edit((d) => ({ ...d, password: v }))}
            />
          </div>
        </FormSectionCard>

        <FormSectionCard icon={Mail} title={t("mail.messages")} description={t("mail.messages.description")}>
          <div className="flex flex-col gap-4">
            <TextField
              id={fid("from")}
              label={t("mail.from")}
              hint={t("mail.from.hint")}
              type="email"
              autoComplete="off"
              value={draft.from}
              error={err("from")}
              onChange={(v) => edit((d) => ({ ...d, from: v }))}
            />
            <TextField
              id={fid("prefix")}
              label={t("mail.subjectPrefix")}
              hint={t("mail.subjectPrefix.hint")}
              value={draft.subjectPrefix}
              onChange={(v) => edit((d) => ({ ...d, subjectPrefix: v }))}
            />
            <TextField
              id={fid("url")}
              label={t("mail.linkUrl")}
              hint={t("mail.linkUrl.hint")}
              inputMode="url"
              value={draft.artifactoryUrl}
              error={err("artifactoryUrl")}
              onChange={(v) => edit((d) => ({ ...d, artifactoryUrl: v }))}
            />
          </div>
        </FormSectionCard>
      </div>

      {save.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(save.error)}</AlertDescription>
        </Alert>
      ) : null}

      <SaveBar
        label={t("mail.bar")}
        dirty={dirty}
        pending={save.isPending}
        saveLabel={t("mail.save")}
        status={dirty ? (tried && invalid ? t("mail.invalid", { count: Object.keys(problems).length }) : t("settings.unsaved")) : done}
        onDiscard={() => {
          save.reset();
          setTried(false);
          setDraft(mailDraft(stored));
        }}
      />
    </form>
  );
}

/** Send one message through the stored settings; changes must be saved first. */
function TestMail({ stored, dirty }: { stored: MailSettings; dirty: boolean }) {
  const { t } = useI18n();
  const id = useId();
  const [to, setTo] = useState("");
  const [tried, setTried] = useState(false);
  const send = useMutation({ mutationFn: (address: string) => smtp.test(address) });
  const problem = emailProblem(to);
  const blocked = dirty ? t("mail.test.saveFirst") : !stored.enabled ? t("mail.test.off") : undefined;

  return (
    <FormSectionCard icon={Send} title={t("mail.test")} description={t("mail.test.description")}>
      <form
        noValidate
        aria-label={t("mail.test")}
        className="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          setTried(true);
          if (problem || blocked || send.isPending) return;
          send.mutate(to.trim());
        }}
      >
        <div className="flex flex-wrap items-end gap-2">
          <div className="min-w-64 flex-1">
            <TextField
              id={`${id}-to`}
              label={t("mail.test.to")}
              type="email"
              autoComplete="email"
              value={to}
              error={problem && (tried || problem === "email") ? t(MAIL_PROBLEM_KEYS[problem]) : undefined}
              onChange={(v) => {
                send.reset();
                setTo(v);
              }}
            />
          </div>
          <Button type="submit" disabled={Boolean(blocked) || send.isPending} aria-describedby={blocked ? `${id}-blocked` : undefined}>
            <Send aria-hidden="true" />
            {send.isPending ? t("mail.test.sending") : t("mail.test.send")}
          </Button>
        </div>
        {blocked ? (
          <p id={`${id}-blocked`} className="text-sm text-muted-foreground">
            {blocked}
          </p>
        ) : null}
        <div aria-live="polite">
          {send.isSuccess ? (
            <Alert role="note">
              <AlertDescription>{send.data.message || t("mail.test.sent", { to: send.variables })}</AlertDescription>
            </Alert>
          ) : send.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{t("mail.test.failed", { reason: message(send.error) })}</AlertDescription>
            </Alert>
          ) : null}
        </div>
      </form>
    </FormSectionCard>
  );
}
