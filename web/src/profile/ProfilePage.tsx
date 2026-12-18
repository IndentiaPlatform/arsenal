/**
 * Profile (task 5.5). `/profile`, reached from the user menu: the account
 * (name, e-mail), a password change with the expiration policy as a hint,
 * and the user's own identity tokens: generate one (shown once) and revoke.
 * `?generate=1` (the user menu's Generate token shortcut) opens the dialog.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { KeyRound, Lock, Plus, UserRound } from "lucide-react";
import { useMemo, useState, type FormEvent } from "react";
import { useSearchParams } from "react-router";
import { DataTable } from "@indentia/ui/ops/data";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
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
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { access, profile, queries, type CreateTokenResponse, type CurrentUser } from "../api";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { TextField } from "../repositories/fields";
import { SecretField, useDuration } from "../tokens/GenerateTokenDialog";
import type { TokenRow } from "../tokens/model";
import { messageOf } from "../users/UserSheet";
import { TwoFactorSection } from "./TwoFactorSection";
import {
  changePasswordRequest,
  emptyPasswordDraft,
  expiryHint,
  identityTokenRequest,
  ownTokenRows,
  passwordProblems,
  type PasswordDraft,
  type PasswordProblems,
} from "./model";

const PROBLEM_KEYS: Record<"required" | "same" | "mismatch", MessageKey> = {
  required: "profile.password.required",
  same: "profile.password.same",
  mismatch: "profile.password.mismatch",
};

export function ProfilePage() {
  const { t } = useI18n();
  const me = useQuery(queries.me());
  const [status, setStatus] = useState("");

  let body;
  if (me.isPending) body = <Loading />;
  else if (me.isError) body = <ErrorState error={me.error} onRetry={() => void me.refetch()} />;
  else
    body = (
      <div className="flex flex-col gap-4">
        <AccountSection user={me.data} />
        {served("POST /artifactory/api/security/users/authorization/changePassword") ? <PasswordSection user={me.data} onChanged={setStatus} /> : null}
        <TwoFactorSection user={me.data} onStatus={setStatus} />
        <IdentityTokensSection user={me.data} onStatus={setStatus} />
      </div>
    );

  return (
    <section className="flex flex-col gap-4">
      <PageHeading title={t("profile.title")} description={t("profile.description")} />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      {body}
    </section>
  );
}

function AccountSection({ user }: { user: CurrentUser }) {
  const { t } = useI18n();
  return (
    <FormSectionCard icon={UserRound} title={t("profile.account")} description={t("profile.account.hint")}>
      <dl className="grid gap-x-6 gap-y-2 text-sm sm:grid-cols-[max-content_1fr]">
        <dt className="text-muted-foreground">{t("profile.username")}</dt>
        <dd className="flex items-center gap-2 font-medium">
          {user.username}
          {user.is_admin ? <Badge>{t("profile.admin")}</Badge> : null}
        </dd>
        {user.display_name ? (
          <>
            <dt className="text-muted-foreground">{t("profile.displayName")}</dt>
            <dd>{user.display_name}</dd>
          </>
        ) : null}
        <dt className="text-muted-foreground">{t("profile.email")}</dt>
        <dd>{user.email || <span className="text-muted-foreground">{t("profile.email.none")}</span>}</dd>
      </dl>
    </FormSectionCard>
  );
}

function PasswordSection({ user, onChanged }: { user: CurrentUser; onChanged: (message: string) => void }) {
  const { t } = useI18n();
  const policy = useQuery(queries.passwordExpirationPolicy());
  const [draft, setDraft] = useState(emptyPasswordDraft);
  const [touched, setTouched] = useState(false);
  const problems = passwordProblems(draft);
  const set = (patch: Partial<PasswordDraft>) => setDraft((d) => ({ ...d, ...patch }));
  const problem = (k: keyof PasswordProblems) => {
    const code = problems[k];
    return touched && code ? t(PROBLEM_KEYS[code]) : undefined;
  };

  const save = useMutation({
    mutationFn: () => profile.changePassword(changePasswordRequest(user.username, draft)),
    onSuccess: () => {
      setDraft(emptyPasswordDraft());
      setTouched(false);
      onChanged(t("profile.password.changed"));
    },
  });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (Object.keys(problems).length === 0) save.mutate();
  };

  const hint = expiryHint(policy.data);
  const policyText = policy.isPending
    ? t("common.loading")
    : policy.isError
      ? t("profile.policy.unknown")
      : hint.kind === "expires"
        ? t(hint.notify ? "profile.policy.expiresNotify" : "profile.policy.expires", { days: hint.days })
        : t("profile.policy.none");

  return (
    <FormSectionCard icon={Lock} title={t("profile.password")} description={t("profile.password.hint")}>
      <form noValidate onSubmit={submit} aria-label={t("profile.password.form")} className="flex max-w-md flex-col gap-4">
        {/* For password managers: the account this password belongs to. */}
        <input type="text" name="username" autoComplete="username" value={user.username} readOnly hidden />
        <TextField
          id="profile-current"
          type="password"
          autoComplete="current-password"
          label={t("profile.password.current")}
          value={draft.current}
          onChange={(v) => set({ current: v })}
          error={problem("current")}
        />
        <TextField
          id="profile-new"
          type="password"
          autoComplete="new-password"
          label={t("profile.password.new")}
          hint={policyText}
          value={draft.next}
          onChange={(v) => set({ next: v })}
          error={problem("next")}
        />
        <TextField
          id="profile-confirm"
          type="password"
          autoComplete="new-password"
          label={t("profile.password.confirm")}
          value={draft.confirm}
          onChange={(v) => set({ confirm: v })}
          error={problem("confirm")}
        />
        {save.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{messageOf(save.error)}</AlertDescription>
          </Alert>
        ) : null}
        <div>
          <Button type="submit" disabled={save.isPending}>
            {t("profile.password.submit")}
          </Button>
        </div>
      </form>
    </FormSectionCard>
  );
}

function IdentityTokensSection({ user, onStatus }: { user: CurrentUser; onStatus: (message: string) => void }) {
  const { t, locale } = useI18n();
  const client = useQueryClient();
  const [params, setParams] = useSearchParams();
  const generating = params.get("generate") === "1";
  const list = useQuery(queries.ownTokens());
  const rows = useMemo(() => ownTokenRows(list.data ?? [], user.username), [list.data, user.username]);
  const [pending, setPending] = useState<TokenRow>();
  const now = list.dataUpdatedAt / 1000;
  const fmt = (epoch?: number) => (epoch ? new Date(epoch * 1000).toLocaleString(locale === "nl" ? "nl-NL" : "en-GB") : "");

  const setGenerating = (on: boolean) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (on) p.set("generate", "1");
        else p.delete("generate");
        return p;
      },
      { replace: true },
    );

  const revoke = useMutation({
    mutationFn: (id: string) => access.revokeToken(id),
    onSuccess: (_r, id) => {
      onStatus(t("tokens.revoked", { ids: id }));
      setPending(undefined);
    },
    onSettled: () => client.invalidateQueries({ queryKey: queries.keys.tokens }),
  });

  const columns: ColumnDef<TokenRow, unknown>[] = [
    {
      id: "description",
      accessorKey: "description",
      header: t("tokens.col.description"),
      cell: ({ row }) => (
        <span className="flex flex-col">
          <span className="font-medium">{row.original.description || <span className="text-muted-foreground">{t("profile.tokens.noDescription")}</span>}</span>
          <span className="font-mono text-[11px] text-muted-foreground">{row.original.id}</span>
        </span>
      ),
    },
    {
      id: "issued",
      accessorFn: (r) => r.issued ?? 0,
      header: t("tokens.col.issued"),
      cell: ({ row }) => fmt(row.original.issued) || <span className="text-muted-foreground">—</span>,
    },
    {
      id: "expiry",
      accessorFn: (r) => r.expiry ?? Number.MAX_SAFE_INTEGER,
      header: t("tokens.col.expiry"),
      cell: ({ row }) =>
        !row.original.expiry ? (
          t("tokens.never")
        ) : row.original.expiry < now ? (
          <span className="flex items-center gap-1">
            {fmt(row.original.expiry)}
            <Badge variant="destructive">{t("tokens.expired")}</Badge>
          </span>
        ) : (
          fmt(row.original.expiry)
        ),
    },
    {
      id: "actions",
      enableSorting: false,
      header: () => <span className="sr-only">{t("tokens.col.actions")}</span>,
      cell: ({ row }) => (
        <Button
          variant="outline"
          size="sm"
          aria-label={t("tokens.revokeOne", { id: row.original.id })}
          onClick={() => {
            revoke.reset();
            setPending(row.original);
          }}
        >
          {t("tokens.revoke")}
        </Button>
      ),
    },
  ];

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (rows.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("profile.tokens.empty")}</EmptyTitle>
          <EmptyDescription>{t("profile.tokens.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button onClick={() => setGenerating(true)}>
            <Plus aria-hidden="true" />
            {t("profile.tokens.generate")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  else
    body = (
      <section aria-label={t("profile.tokens.list")}>
        <DataTable columns={columns} data={rows} getRowId={(r) => r.id} maxHeight="50vh" emptyLabel={t("profile.tokens.empty")} />
      </section>
    );

  return (
    <FormSectionCard
      icon={KeyRound}
      title={t("profile.tokens")}
      description={t("profile.tokens.hint")}
      learnMore={
        rows.length > 0 ? (
          <Button size="sm" onClick={() => setGenerating(true)}>
            <Plus aria-hidden="true" />
            {t("profile.tokens.generate")}
          </Button>
        ) : undefined
      }
    >
      {body}
      {generating ? <IdentityTokenDialog onClose={() => setGenerating(false)} onCreated={onStatus} /> : null}
      {pending ? (
        <AlertDialog open onOpenChange={(o) => (o ? null : setPending(undefined))}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>{t("tokens.revoke.title", { id: pending.description || pending.id })}</AlertDialogTitle>
              <AlertDialogDescription>{t("tokens.revoke.hint")}</AlertDialogDescription>
            </AlertDialogHeader>
            {revoke.isError ? (
              <Alert variant="destructive" role="alert">
                <AlertDescription>{messageOf(revoke.error)}</AlertDescription>
              </Alert>
            ) : null}
            <AlertDialogFooter>
              <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
              <AlertDialogAction
                variant="destructive"
                disabled={revoke.isPending}
                onClick={(e) => {
                  // Stay open until the server answered, so an error can be shown.
                  e.preventDefault();
                  revoke.mutate(pending.id);
                }}
              >
                {t("tokens.revoke")}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      ) : null}
    </FormSectionCard>
  );
}

function IdentityTokenDialog({ onClose, onCreated }: { onClose: () => void; onCreated: (message: string) => void }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const duration = useDuration();
  const [description, setDescription] = useState("");
  const [created, setCreated] = useState<CreateTokenResponse>();

  const save = useMutation({
    mutationFn: () => access.createToken(identityTokenRequest(description)),
    onSuccess: async (res) => {
      setCreated(res);
      onCreated(t("tokens.created", { id: res.token_id }));
      await client.invalidateQueries({ queryKey: queries.keys.tokens });
    },
  });

  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t("profile.tokens.generate")}</DialogTitle>
          <DialogDescription>{created ? t("tokens.generate.once") : t("profile.tokens.generate.hint")}</DialogDescription>
        </DialogHeader>
        {created ? (
          <div className="flex flex-col gap-3">
            <Alert role="status">
              <AlertTitle>{t("tokens.created", { id: created.token_id })}</AlertTitle>
              <AlertDescription>
                {created.expires_in ? t("tokens.generate.validFor", { duration: duration(created.expires_in) }) : t("tokens.generate.noExpiry")}
              </AlertDescription>
            </Alert>
            <SecretField id="identity-token-value" label={t("tokens.generate.value")} value={created.access_token} />
            <DialogFooter>
              <Button type="button" onClick={onClose}>
                {t("tokens.generate.done")}
              </Button>
            </DialogFooter>
          </div>
        ) : (
          <form
            noValidate
            aria-label={t("profile.tokens.generate.form")}
            className="flex flex-col gap-4"
            onSubmit={(e) => {
              e.preventDefault();
              save.mutate();
            }}
          >
            <TextField
              id="identity-token-description"
              label={t("profile.tokens.field.description")}
              hint={t("profile.tokens.field.descriptionHint")}
              value={description}
              onChange={setDescription}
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
