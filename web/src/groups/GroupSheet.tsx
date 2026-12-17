/**
 * Create and edit drawer of `/admin/groups` (task 5.2): name (new groups
 * only), description, auto-join, administrator privileges and members, plus
 * the permissions that name the group. A new group is one `POST`; an edit sends
 * only what changed: `PATCH` of the group and `PATCH …/members`.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from "@indentia/ui/primitives/sheet";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { groups, queries } from "../api";
import { NameChipsField } from "../components/NameChipsField";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField, TextField } from "../repositories/fields";
import { messageOf } from "../users/UserSheet";
import { groupChanges } from "../users/model";
import {
  emptyGroupDraft,
  externalRealmOf,
  groupCreateBody,
  groupDraftOf,
  groupPatch,
  groupProblems,
  type GroupDraft,
  type GroupProblems,
} from "./model";

const PROBLEM_KEYS: Record<string, MessageKey> = {
  required: "groups.problem.nameRequired",
  invalid: "groups.problem.nameInvalid",
  adminAutoJoin: "groups.problem.adminAutoJoin",
};

/** `name` undefined = new group. */
export function GroupSheet({ name, onClose, onSaved }: { name?: string; onClose: () => void; onSaved: (message: string) => void }) {
  const { t } = useI18n();
  const creating = name === undefined;
  const detail = useQuery({ ...queries.group(name ?? ""), enabled: !creating });
  return (
    <Sheet open onOpenChange={(o) => (o ? null : onClose())}>
      <SheetContent closeLabel={t("common.close")} className="w-full overflow-y-auto sm:max-w-lg">
        <SheetHeader>
          <SheetTitle>{creating ? t("groups.new.title") : t("groups.edit.title", { name })}</SheetTitle>
          <SheetDescription>{creating ? t("groups.new.hint") : t("groups.edit.hint")}</SheetDescription>
        </SheetHeader>
        {creating ? (
          <GroupForm initial={emptyGroupDraft()} creating onClose={onClose} onSaved={onSaved} />
        ) : detail.isPending ? (
          <Loading />
        ) : detail.isError ? (
          <div className="px-4">
            <ErrorState error={detail.error} onRetry={() => void detail.refetch()} />
          </div>
        ) : (
          <>
            {externalRealmOf(detail.data) ? (
              <Alert role="note" className="mx-4 w-auto">
                <AlertDescription>{t("groups.external.note", { realm: externalRealmOf(detail.data) })}</AlertDescription>
              </Alert>
            ) : null}
            <GroupForm key={detail.dataUpdatedAt} initial={groupDraftOf(detail.data)} onClose={onClose} onSaved={onSaved} />
            <GroupPermissions name={detail.data.name} />
          </>
        )}
      </SheetContent>
    </Sheet>
  );
}

function GroupForm({
  initial,
  creating = false,
  onClose,
  onSaved,
}: {
  initial: GroupDraft;
  creating?: boolean;
  onClose: () => void;
  onSaved: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [draft, setDraft] = useState(initial);
  const [touched, setTouched] = useState(false);
  const problems = groupProblems(draft, creating);
  const set = (patch: Partial<GroupDraft>) => setDraft((d) => ({ ...d, ...patch }));
  const problem = (k: keyof GroupProblems) => {
    const code = problems[k];
    // The admin/auto-join conflict shows at once; a missing name after a save attempt.
    return code && (touched || k === "autoJoin") ? t(PROBLEM_KEYS[code]) : undefined;
  };

  const save = useMutation({
    mutationFn: async () => {
      if (creating) {
        await groups.create(groupCreateBody(draft));
        return;
      }
      const patch = groupPatch(initial, draft);
      if (patch) await groups.patch(initial.name, patch);
      const members = groupChanges(initial.members, draft.members);
      if (members) await groups.patchMembers(initial.name, members.add, members.remove);
    },
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: queries.keys.groups });
      onSaved(t(creating ? "groups.created" : "groups.saved", { name: draft.name.trim() }));
      onClose();
    },
    // A partial edit may have reached the server: show the current state next time.
    onError: () => void client.invalidateQueries({ queryKey: queries.keys.groups, refetchType: "none" }),
  });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (Object.keys(problems).length === 0) save.mutate();
  };
  const autoJoinError = problem("autoJoin");

  return (
    <form noValidate onSubmit={submit} aria-label={t("groups.form")} className="flex flex-col gap-4 px-4">
      {creating ? (
        <TextField id="group-name" label={t("groups.field.name")} value={draft.name} onChange={(name) => set({ name })} autoComplete="off" error={problem("name")} />
      ) : null}
      <TextField
        id="group-description"
        label={t("groups.field.description")}
        value={draft.description}
        onChange={(description) => set({ description })}
        multiline
      />
      <SwitchField id="group-auto-join" label={t("groups.field.autoJoin")} hint={t("groups.field.autoJoin.hint")} checked={draft.autoJoin} onChange={(autoJoin) => set({ autoJoin })} />
      <SwitchField id="group-admin" label={t("groups.field.admin")} hint={t("groups.field.admin.hint")} checked={draft.admin} onChange={(admin) => set({ admin })} />
      {autoJoinError ? (
        <p role="alert" className="text-sm text-destructive">
          {autoJoinError}
        </p>
      ) : null}
      <NameChipsField
        id="group-member"
        label={t("groups.field.members")}
        names={draft.members}
        onChange={(members) => set({ members })}
        noneText={t("groups.member.none")}
        addLabel={t("groups.member.add")}
        removeLabel={(user) => t("groups.member.remove", { user })}
        hint={t("groups.member.hint")}
      />
      {save.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{messageOf(save.error)}</AlertDescription>
        </Alert>
      ) : null}
      {touched && problems.name ? (
        <p role="alert" className="text-sm text-destructive">
          {t("users.problem.fix")}
        </p>
      ) : null}
      <SheetFooter className="flex-row justify-end px-0">
        <Button type="button" variant="outline" onClick={onClose}>
          {t("common.cancel")}
        </Button>
        <Button type="submit" disabled={save.isPending}>
          {save.isPending ? t("users.saving") : creating ? t("groups.create") : t("users.save")}
        </Button>
      </SheetFooter>
    </form>
  );
}

/** Permission targets that grant the group something (read-only). */
function GroupPermissions({ name }: { name: string }) {
  const { t } = useI18n();
  const perms = useQuery(queries.permissions("group", name));
  let body;
  if (perms.isPending) body = <Loading />;
  else if (perms.isError) body = <ErrorState error={perms.error} onRetry={() => void perms.refetch()} />;
  else if (perms.data.length === 0) body = <p className="text-sm text-muted-foreground">{t("groups.permissions.none")}</p>;
  else {
    body = (
      <Table>
        <TableHeader>
          <TableRow>
            <TableHead>{t("groups.permissions.target")}</TableHead>
            <TableHead>{t("groups.permissions.resources")}</TableHead>
            <TableHead>{t("groups.permissions.actions")}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {perms.data.map((p) => (
            <TableRow key={p.name}>
              <TableCell className="font-medium">{p.name}</TableCell>
              <TableCell className="whitespace-normal">{(p.repo?.repositories ?? []).join(", ") || "—"}</TableCell>
              <TableCell>
                <span className="flex flex-wrap gap-1">
                  {(p.repo?.actions ?? p.build?.actions ?? []).map((a) => (
                    <Badge key={a} variant="outline">
                      {a}
                    </Badge>
                  ))}
                </span>
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
    );
  }
  return (
    <section aria-labelledby="group-permissions" className="flex flex-col gap-2 px-4 pb-4">
      <h3 id="group-permissions" className="text-sm font-medium">
        {t("groups.permissions")}
      </h3>
      {body}
    </section>
  );
}
