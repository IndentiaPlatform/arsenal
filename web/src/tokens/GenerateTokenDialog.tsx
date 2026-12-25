/**
 * Generate token dialog of `/admin/tokens` (task 5.4): description, scope
 * (user, admin, groups or project role), user name, groups or project and
 * role, service, expiry (default from the server), refreshable and audience.
 * After `POST /access/api/v1/tokens` the token is shown once, with copy.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Field, FieldDescription, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { access, queries, type CreateTokenResponse } from "../api";
import { CopyButton } from "../components/CopyButton";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField, TextField } from "../repositories/fields";
import { messageOf } from "../users/UserSheet";
import {
  durationParts,
  emptyTokenDraft,
  EXPIRY_CHOICES,
  hasTokenProblems,
  tokenProblems,
  tokenRequest,
  type TokenDraft,
  type TokenProblems,
} from "./model";

const KINDS: { value: TokenDraft["kind"]; key: MessageKey }[] = [
  { value: "user", key: "tokens.scope.user" },
  { value: "admin", key: "tokens.scope.admin" },
  { value: "groups", key: "tokens.scope.groups" },
  { value: "role", key: "tokens.scope.role" },
];

const PROBLEM_KEYS: Record<keyof TokenProblems, Record<"required" | "invalid", MessageKey>> = {
  username: { required: "tokens.problem.usernameRequired", invalid: "tokens.problem.nameInvalid" },
  groups: { required: "tokens.problem.groupsRequired", invalid: "tokens.problem.nameInvalid" },
  project: { required: "tokens.problem.projectRequired", invalid: "tokens.problem.nameInvalid" },
  role: { required: "tokens.problem.roleRequired", invalid: "tokens.problem.nameInvalid" },
};

/** "2 hours", "1 year", … */
export function useDuration() {
  const { t } = useI18n();
  return (seconds: number) => {
    const [value, unit] = durationParts(seconds);
    return value === 1 ? t(`tokens.duration.${unit}.one`) : t(`tokens.duration.${unit}`, { count: value });
  };
}

export function GenerateTokenDialog({ onClose, onCreated }: { onClose: () => void; onCreated: (message: string) => void }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const duration = useDuration();
  const defaultExpiry = useQuery(queries.tokenDefaultExpiry());
  const [draft, setDraft] = useState(emptyTokenDraft);
  const [touched, setTouched] = useState(false);
  const [created, setCreated] = useState<CreateTokenResponse>();
  const problems = tokenProblems(draft);
  const set = (patch: Partial<TokenDraft>) => setDraft((d) => ({ ...d, ...patch }));
  const problem = (k: keyof TokenProblems) => {
    const code = problems[k];
    return touched && code ? t(PROBLEM_KEYS[k][code]) : undefined;
  };

  const save = useMutation({
    mutationFn: () => access.createToken(tokenRequest(draft)),
    onSuccess: async (res) => {
      setCreated(res);
      onCreated(t("tokens.created", { id: res.token_id }));
      await client.invalidateQueries({ queryKey: queries.keys.tokens });
    },
  });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (!hasTokenProblems(problems)) save.mutate();
  };

  const defaultLabel = defaultExpiry.isSuccess
    ? defaultExpiry.data === 0
      ? t("tokens.expiry.defaultNever")
      : t("tokens.expiry.defaultOf", { duration: duration(defaultExpiry.data) })
    : t("tokens.expiry.default");
  const expiryLabel = (c: (typeof EXPIRY_CHOICES)[number]) =>
    c === "default" ? defaultLabel : c === "never" ? t("tokens.expiry.never") : duration(Number(c));

  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t("tokens.generate.title")}</DialogTitle>
          <DialogDescription>{created ? t("tokens.generate.once") : t("tokens.generate.hint")}</DialogDescription>
        </DialogHeader>
        {created ? (
          <div className="flex flex-col gap-3">
            <Alert role="status">
              <AlertTitle>{t("tokens.created", { id: created.token_id })}</AlertTitle>
              <AlertDescription>
                {created.expires_in ? t("tokens.generate.validFor", { duration: duration(created.expires_in) }) : t("tokens.generate.noExpiry")}
              </AlertDescription>
            </Alert>
            <SecretField id="token-value" label={t("tokens.generate.value")} value={created.access_token} />
            {created.refresh_token ? (
              <SecretField id="token-refresh" label={t("tokens.generate.refresh")} value={created.refresh_token} />
            ) : null}
            <DialogFooter>
              <Button type="button" onClick={onClose}>
                {t("tokens.generate.done")}
              </Button>
            </DialogFooter>
          </div>
        ) : (
          <form noValidate onSubmit={submit} aria-label={t("tokens.generate.form")} className="flex flex-col gap-4">
            <TextField id="token-description" label={t("tokens.field.description")} value={draft.description} onChange={(v) => set({ description: v })} />
            <Field>
              <FieldLabel htmlFor="token-scope">{t("tokens.field.scope")}</FieldLabel>
              <NativeSelect id="token-scope" value={draft.kind} onChange={(e) => set({ kind: e.target.value as TokenDraft["kind"] })}>
                {KINDS.map((k) => (
                  <NativeSelectOption key={k.value} value={k.value}>
                    {t(k.key)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
              <FieldDescription>{t(`tokens.scopeHint.${draft.kind}`)}</FieldDescription>
            </Field>
            {draft.kind === "groups" ? (
              <TextField
                id="token-groups"
                label={t("tokens.field.groups")}
                hint={t("tokens.field.groupsHint")}
                value={draft.groups}
                onChange={(v) => set({ groups: v })}
                error={problem("groups")}
              />
            ) : null}
            {draft.kind === "role" ? (
              <div className="grid gap-4 sm:grid-cols-2">
                <TextField id="token-project" label={t("tokens.field.project")} value={draft.project} onChange={(v) => set({ project: v })} error={problem("project")} />
                <TextField id="token-role" label={t("tokens.field.role")} value={draft.role} onChange={(v) => set({ role: v })} error={problem("role")} />
              </div>
            ) : null}
            <TextField
              id="token-username"
              label={draft.kind === "user" || draft.kind === "admin" ? t("tokens.field.username") : t("tokens.field.usernameOptional")}
              hint={t("tokens.field.usernameHint")}
              value={draft.username}
              onChange={(v) => set({ username: v })}
              error={problem("username")}
            />
            <div className="grid gap-4 sm:grid-cols-2">
              <Field>
                <FieldLabel htmlFor="token-service">{t("tokens.field.service")}</FieldLabel>
                <NativeSelect id="token-service" value={draft.service} onChange={(e) => set({ service: e.target.value as TokenDraft["service"] })}>
                  <NativeSelectOption value="arsenal">{t("tokens.service.arsenal")}</NativeSelectOption>
                  <NativeSelectOption value="all">{t("tokens.service.all")}</NativeSelectOption>
                </NativeSelect>
              </Field>
              <Field>
                <FieldLabel htmlFor="token-expiry">{t("tokens.field.expiry")}</FieldLabel>
                <NativeSelect id="token-expiry" value={draft.expiry} onChange={(e) => set({ expiry: e.target.value as TokenDraft["expiry"] })}>
                  {EXPIRY_CHOICES.map((c) => (
                    <NativeSelectOption key={c} value={c}>
                      {expiryLabel(c)}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
                {defaultExpiry.isError ? <FieldDescription>{t("tokens.expiry.defaultUnknown")}</FieldDescription> : null}
              </Field>
            </div>
            <SwitchField
              id="token-refreshable"
              label={t("tokens.field.refreshable")}
              hint={t("tokens.field.refreshableHint")}
              checked={draft.refreshable}
              onChange={(v) => set({ refreshable: v })}
            />
            <TextField
              id="token-audience"
              label={t("tokens.field.audience")}
              hint={t("tokens.field.audienceHint")}
              value={draft.audience}
              onChange={(v) => set({ audience: v })}
            />
            {save.isError ? (
              <Alert variant="destructive" role="alert">
                <AlertDescription>{messageOf(save.error)}</AlertDescription>
              </Alert>
            ) : null}
            <DialogFooter>
              <Button type="button" variant="outline" onClick={onClose}>
                {t("common.cancel")}
              </Button>
              <Button type="submit" disabled={save.isPending}>
                {t("tokens.generate.submit")}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}

export function SecretField({ id, label, value }: { id: string; label: string; value: string }) {
  const { t } = useI18n();
  return (
    <Field>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <div className="flex items-center gap-2">
        <Input id={id} readOnly value={value} className="font-mono text-xs" onFocus={(e) => e.currentTarget.select()} />
        <CopyButton text={value} label={t("tokens.copy", { label })} />
      </div>
    </Field>
  );
}
