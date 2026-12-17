/**
 * Dialogs of a project's members (task 6.2): **Add members** (users and
 * groups typed as chips, roles ticked) and **Edit roles** of one member.
 * Both `PUT /access/api/v1/projects/{key}/users|groups/{name}` with the
 * member's whole role list.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useId, useState, type FormEvent } from "react";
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
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { FieldDescription, FieldError, FieldLegend, FieldSet } from "@indentia/ui/primitives/field";
import { Label } from "@indentia/ui/primitives/label";
import { projects, queries, type ProjectMemberKind } from "../api";
import { NameChipsField } from "../components/NameChipsField";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { messageOf } from "../users/UserSheet";
import {
  addMembersProblems,
  addMembersRequests,
  emptyAddMembersDraft,
  roleScope,
  sameRoles,
  sortRolesForPicking,
  toggleRole,
  type AddMembersDraft,
  type MemberRequest,
  type MemberRow,
} from "./members";

/** The project's roles as a labelled group of checkboxes, project roles first. */
function RoleChecklist({ projectKey, value, onChange, invalid }: { projectKey: string; value: string[]; onChange: (roles: string[]) => void; invalid?: string }) {
  const { t } = useI18n();
  const id = useId();
  const list = useQuery(queries.projectRoleList(projectKey));
  return (
    <FieldSet aria-invalid={invalid ? true : undefined}>
      <FieldLegend variant="label">{t("projectMembers.field.roles")}</FieldLegend>
      <FieldDescription>{t("projectMembers.field.roles.hint")}</FieldDescription>
      {list.isPending ? (
        <Loading />
      ) : list.isError ? (
        <ErrorState error={list.error} onRetry={() => void list.refetch()} />
      ) : list.data.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("projectMembers.roles.none")}</p>
      ) : (
        <ul className="flex max-h-64 flex-col gap-2 overflow-y-auto rounded-md border p-3">
          {sortRolesForPicking(list.data).map((r, i) => (
            <li key={r.name} className="flex items-start gap-2">
              <Checkbox id={`${id}-${i}`} checked={value.includes(r.name)} onCheckedChange={(on) => onChange(toggleRole(value, r.name, on === true))} />
              <div className="flex flex-col gap-0.5">
                <Label htmlFor={`${id}-${i}`} className="flex flex-wrap items-center gap-2">
                  {r.name}
                  <Badge variant={roleScope(r.type) === "project" ? "default" : "secondary"}>
                    {roleScope(r.type) === "project" ? t("projectRoles.scope.project") : t("projectRoles.scope.global")}
                  </Badge>
                </Label>
                {r.description ? <span className="text-xs text-muted-foreground">{r.description}</span> : null}
              </div>
            </li>
          ))}
        </ul>
      )}
      {invalid ? <FieldError>{invalid}</FieldError> : null}
    </FieldSet>
  );
}

type Outcome = { request: MemberRequest; error?: string };

export function AddMembersDialog({
  projectKey,
  current,
  onClose,
  onAdded,
}: {
  projectKey: string;
  current: MemberRow[];
  onClose: () => void;
  onAdded: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [draft, setDraft] = useState<AddMembersDraft>(emptyAddMembersDraft);
  const [touched, setTouched] = useState(false);
  const problems = addMembersProblems(draft);
  const set = (patch: Partial<AddMembersDraft>) => setDraft((d) => ({ ...d, ...patch }));

  const add = useMutation({
    mutationFn: async (requests: MemberRequest[]): Promise<Outcome[]> => {
      const out: Outcome[] = [];
      for (const request of requests) {
        try {
          await projects.setMember(projectKey, request.kind, request.name, request.roles);
          out.push({ request });
        } catch (e) {
          out.push({ request, error: messageOf(e) });
        }
      }
      return out;
    },
    onSuccess: async (out) => {
      await client.invalidateQueries({ queryKey: queries.keys.projectMembers(projectKey) });
      const failed = out.filter((o) => o.error);
      const done = out.length - failed.length;
      if (failed.length === 0) {
        onAdded(t("projectMembers.added", { count: done }));
        onClose();
        return;
      }
      if (done > 0) onAdded(t("projectMembers.added", { count: done }));
      // Keep only the members that failed, so a retry sends just those.
      set({
        users: failed.filter((o) => o.request.kind === "users").map((o) => o.request.name),
        groups: failed.filter((o) => o.request.kind === "groups").map((o) => o.request.name),
      });
    },
  });
  const failures = add.data?.filter((o) => o.error) ?? [];

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (Object.keys(problems).length > 0) return;
    add.mutate(addMembersRequests(draft, current));
  };

  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{t("projectMembers.add.title")}</DialogTitle>
          <DialogDescription>{t("projectMembers.add.hint", { key: projectKey })}</DialogDescription>
        </DialogHeader>
        <form noValidate onSubmit={submit} aria-label={t("projectMembers.add.title")} className="flex flex-col gap-4">
          <NameChipsField
            id="add-member-user"
            label={t("projectMembers.field.users")}
            names={draft.users}
            onChange={(users) => set({ users })}
            noneText={t("projectMembers.users.none")}
            addLabel={t("projectMembers.users.add")}
            removeLabel={(name) => t("projectMembers.users.remove", { name })}
            hint={t("projectMembers.users.hint")}
            invalid={touched && problems.members ? t("projectMembers.problem.members") : undefined}
          />
          <NameChipsField
            id="add-member-group"
            label={t("projectMembers.field.groups")}
            names={draft.groups}
            onChange={(groups) => set({ groups })}
            noneText={t("projectMembers.groups.none")}
            addLabel={t("projectMembers.groups.add")}
            removeLabel={(name) => t("projectMembers.groups.remove", { name })}
            hint={t("projectMembers.groups.hint")}
          />
          <RoleChecklist
            projectKey={projectKey}
            value={draft.roles}
            onChange={(roles) => set({ roles })}
            invalid={touched && problems.roles ? t("projectMembers.problem.roles") : undefined}
          />
          {failures.length ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>
                <p>{t("projectMembers.add.failed", { count: failures.length })}</p>
                <ul className="list-disc pl-4">
                  {failures.map((f) => (
                    <li key={`${f.request.kind}:${f.request.name}`}>
                      {f.request.name}: {f.error}
                    </li>
                  ))}
                </ul>
              </AlertDescription>
            </Alert>
          ) : null}
          {add.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{messageOf(add.error)}</AlertDescription>
            </Alert>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={add.isPending}>
              {add.isPending ? t("projectMembers.adding") : t("projectMembers.add")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export const KIND_LABEL = { users: "projectMembers.kind.user", groups: "projectMembers.kind.group" } as const satisfies Record<ProjectMemberKind, string>;

export function EditMemberDialog({
  projectKey,
  member,
  onClose,
  onSaved,
}: {
  projectKey: string;
  member: MemberRow;
  onClose: () => void;
  onSaved: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [roles, setRoles] = useState(member.roles);
  const [touched, setTouched] = useState(false);
  const [unchanged, setUnchanged] = useState(false);
  const save = useMutation({
    mutationFn: () => projects.setMember(projectKey, member.kind, member.name, roles),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: queries.keys.projectMembers(projectKey) });
      onSaved(t("projectMembers.saved", { name: member.name }));
      onClose();
    },
  });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (roles.length === 0) return;
    if (sameRoles(roles, member.roles)) {
      setUnchanged(true);
      return;
    }
    save.mutate();
  };
  return (
    <Dialog open onOpenChange={(o) => (o ? null : onClose())}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{t("projectMembers.edit.title", { name: member.name })}</DialogTitle>
          <DialogDescription>{t("projectMembers.edit.hint", { kind: t(KIND_LABEL[member.kind]), key: projectKey })}</DialogDescription>
        </DialogHeader>
        <form noValidate onSubmit={submit} aria-label={t("projectMembers.edit.title", { name: member.name })} className="flex flex-col gap-4">
          <RoleChecklist
            projectKey={projectKey}
            value={roles}
            onChange={(next) => {
              setUnchanged(false);
              setRoles(next);
            }}
            invalid={touched && roles.length === 0 ? t("projectMembers.problem.roles") : undefined}
          />
          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{messageOf(save.error)}</AlertDescription>
            </Alert>
          ) : null}
          {unchanged ? (
            <p role="status" className="text-sm text-muted-foreground">
              {t("roles.unchanged")}
            </p>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("users.saving") : t("users.save")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** Confirmed removal of one member; stays open on a refusal so it can be shown. */
export function RemoveMemberDialog({
  projectKey,
  member,
  onClose,
  onRemoved,
}: {
  projectKey: string;
  member: MemberRow;
  onClose: () => void;
  onRemoved: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const remove = useMutation({
    mutationFn: () => projects.removeMember(projectKey, member.kind, member.name),
    onSuccess: () => onRemoved(t("projectMembers.removed", { name: member.name })),
    onSettled: () => client.invalidateQueries({ queryKey: queries.keys.projectMembers(projectKey) }),
  });
  return (
    <AlertDialog open onOpenChange={(o) => (o ? null : onClose())}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("projectMembers.remove.title", { name: member.name })}</AlertDialogTitle>
          <AlertDialogDescription>{t(member.kind === "users" ? "projectMembers.remove.hint.users" : "projectMembers.remove.hint.groups", { key: projectKey })}</AlertDialogDescription>
        </AlertDialogHeader>
        {remove.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{messageOf(remove.error)}</AlertDescription>
          </Alert>
        ) : null}
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            disabled={remove.isPending}
            onClick={(e) => {
              e.preventDefault();
              remove.mutate();
            }}
          >
            {t("projectMembers.action.remove")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
