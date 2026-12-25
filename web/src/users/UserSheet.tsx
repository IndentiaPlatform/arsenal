/**
 * Create and edit drawer of `/admin/users` (task 5.1): user name (new users
 * only), e-mail, password, administrator, UI access, internal password and
 * group membership. A new user is one `PUT`; an edit sends only what changed:
 * `PATCH` of the user, `PATCH …/groups` and `PUT …/password`.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from "@indentia/ui/primitives/sheet";
import { queries, users } from "../api";
import { NameChipsField } from "../components/NameChipsField";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField, TextField } from "../repositories/fields";
import {
  createBody,
  draftOf,
  draftProblems,
  emptyDraft,
  groupChanges,
  hasProblems,
  MIN_PASSWORD,
  userPatch,
  type DraftProblems,
  type UserDraft,
} from "./model";

export const messageOf = (e: unknown) => (e instanceof Error ? e.message : String(e));

const PROBLEM_KEYS: Record<keyof DraftProblems, Partial<Record<string, MessageKey>>> = {
  username: { required: "users.problem.usernameRequired", invalid: "users.problem.usernameInvalid" },
  email: { required: "users.problem.emailRequired", invalid: "users.problem.emailInvalid" },
  password: { required: "users.problem.passwordRequired", short: "users.problem.passwordShort" },
};

/** `name` undefined = new user. */
export function UserSheet({ name, onClose, onSaved }: { name?: string; onClose: () => void; onSaved: (message: string) => void }) {
  const { t } = useI18n();
  const creating = name === undefined;
  const detail = useQuery({ ...queries.user(name ?? ""), enabled: !creating });
  return (
    <Sheet open onOpenChange={(o) => (o ? null : onClose())}>
      <SheetContent closeLabel={t("common.close")} className="w-full overflow-y-auto sm:max-w-md">
        <SheetHeader>
          <SheetTitle>{creating ? t("users.new.title") : t("users.edit.title", { name })}</SheetTitle>
          <SheetDescription>{creating ? t("users.new.hint") : t("users.edit.hint")}</SheetDescription>
        </SheetHeader>
        {creating ? (
          <UserForm initial={emptyDraft()} creating onClose={onClose} onSaved={onSaved} />
        ) : detail.isPending ? (
          <Loading />
        ) : detail.isError ? (
          <div className="px-4">
            <ErrorState error={detail.error} onRetry={() => void detail.refetch()} />
          </div>
        ) : (
          <UserForm key={detail.dataUpdatedAt} initial={draftOf(detail.data)} onClose={onClose} onSaved={onSaved} />
        )}
      </SheetContent>
    </Sheet>
  );
}

function UserForm({
  initial,
  creating = false,
  onClose,
  onSaved,
}: {
  initial: UserDraft;
  creating?: boolean;
  onClose: () => void;
  onSaved: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [draft, setDraft] = useState(initial);
  const [touched, setTouched] = useState(false);
  const problems = draftProblems(draft, creating);
  const set = (patch: Partial<UserDraft>) => setDraft((d) => ({ ...d, ...patch }));
  const problem = (k: keyof DraftProblems) => {
    const code = problems[k];
    const key = code ? PROBLEM_KEYS[k][code] : undefined;
    return touched && key ? t(key, { min: MIN_PASSWORD }) : undefined;
  };

  const save = useMutation({
    mutationFn: async () => {
      if (creating) {
        await users.create(createBody(draft));
        return;
      }
      const name = initial.username;
      const patch = userPatch(initial, draft);
      if (patch) await users.patch(name, patch);
      const groups = groupChanges(initial.groups, draft.groups);
      if (groups) await users.patchGroups(name, groups.add, groups.remove);
      if (draft.password) await users.setPassword(name, draft.password);
    },
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: queries.keys.users });
      onSaved(t(creating ? "users.created" : "users.saved", { name: draft.username.trim() }));
      onClose();
    },
  });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (!hasProblems(problems)) save.mutate();
  };

  return (
    <form noValidate onSubmit={submit} aria-label={t("users.form")} className="flex flex-1 flex-col gap-4 px-4">
      {creating ? (
        <TextField
          id="user-name"
          label={t("users.field.username")}
          value={draft.username}
          onChange={(username) => set({ username })}
          autoComplete="off"
          error={problem("username")}
        />
      ) : null}
      <TextField
        id="user-email"
        label={t("users.field.email")}
        type="email"
        value={draft.email}
        onChange={(email) => set({ email })}
        autoComplete="off"
        error={problem("email")}
      />
      <TextField
        id="user-password"
        label={creating ? t("users.field.password") : t("users.field.newPassword")}
        type="password"
        value={draft.password}
        onChange={(password) => set({ password })}
        autoComplete="new-password"
        hint={creating ? t("users.field.password.hint", { min: MIN_PASSWORD }) : t("users.field.newPassword.hint", { min: MIN_PASSWORD })}
        error={problem("password")}
      />
      <SwitchField id="user-admin" label={t("users.field.admin")} hint={t("users.field.admin.hint")} checked={draft.admin} onChange={(admin) => set({ admin })} />
      <SwitchField
        id="user-ui"
        label={t("users.field.disableUi")}
        hint={t("users.field.disableUi.hint")}
        checked={draft.disableUiAccess}
        onChange={(disableUiAccess) => set({ disableUiAccess })}
      />
      <SwitchField
        id="user-internal"
        label={t("users.field.internalDisabled")}
        hint={t("users.field.internalDisabled.hint")}
        checked={draft.internalPasswordDisabled}
        onChange={(internalPasswordDisabled) => set({ internalPasswordDisabled })}
      />
      <NameChipsField
        id="user-group"
        label={t("users.field.groups")}
        names={draft.groups}
        onChange={(groups) => set({ groups })}
        noneText={t("users.group.none")}
        addLabel={t("users.group.add")}
        removeLabel={(group) => t("users.group.remove", { group })}
        hint={t("users.group.hint")}
      />
      {save.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{messageOf(save.error)}</AlertDescription>
        </Alert>
      ) : null}
      {touched && hasProblems(problems) ? (
        <p role="alert" className="text-sm text-destructive">
          {t("users.problem.fix")}
        </p>
      ) : null}
      <SheetFooter className="flex-row justify-end px-0">
        <Button type="button" variant="outline" onClick={onClose}>
          {t("common.cancel")}
        </Button>
        <Button type="submit" disabled={save.isPending}>
          {save.isPending ? t("users.saving") : creating ? t("users.create") : t("users.save")}
        </Button>
      </SheetFooter>
    </form>
  );
}
