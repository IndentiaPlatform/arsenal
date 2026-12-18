/**
 * Create, edit and view drawer of `/admin/roles` (task 5.6): name (new roles
 * only), description, environments and the action grid (resource × verb).
 * A new role is one `POST` as a custom global role; an edit `PUT`s the whole
 * role and only when something changed. Predefined roles open read-only.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from "@indentia/ui/primitives/sheet";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import type { GlobalRole } from "../api";
import { NameChipsField } from "../components/NameChipsField";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { TextField } from "../repositories/fields";
import { messageOf } from "../users/UserSheet";
import {
  ACTION_NAMES,
  GRID_VERBS,
  RESOURCES,
  actionOf,
  emptyRoleDraft,
  roleBody,
  roleChanged,
  roleDraftOf,
  roleProblems,
  toggleRoleAction,
  type RoleDraft,
} from "./model";
import { RESOURCE_KEYS, VERB_KEYS } from "./labels";
import { globalRoleSource, type RoleSource } from "./source";

const PROBLEM_KEYS: Record<string, MessageKey> = {
  "name.required": "roles.problem.nameRequired",
  "name.invalid": "roles.problem.nameInvalid",
  "name.taken": "roles.problem.nameTaken",
  "environments.required": "roles.problem.environments",
  "actions.required": "roles.problem.actions",
};

/** `name` undefined = new role; `existing` = names already taken; `source` = global roles unless given. */
export function RoleSheet({
  name,
  existing,
  onClose,
  onSaved,
  source = globalRoleSource,
}: {
  name?: string;
  existing: string[];
  onClose: () => void;
  onSaved: (message: string) => void;
  source?: RoleSource;
}) {
  const { t } = useI18n();
  const creating = name === undefined;
  const detail = useQuery({ queryKey: source.detailKey(name ?? ""), queryFn: ({ signal }) => source.get(name ?? "", signal), enabled: !creating });
  const readOnly = !creating && detail.isSuccess && !source.editable(detail.data.type);
  return (
    <Sheet open onOpenChange={(o) => (o ? null : onClose())}>
      <SheetContent closeLabel={t("common.close")} className="w-full overflow-y-auto sm:max-w-2xl">
        <SheetHeader>
          <SheetTitle>{creating ? t(source.newTitle) : readOnly ? t("roles.view.title", { name }) : t("roles.edit.title", { name })}</SheetTitle>
          <SheetDescription>{creating ? t("roles.new.hint") : readOnly ? t("roles.view.hint") : t("roles.edit.hint")}</SheetDescription>
        </SheetHeader>
        {creating ? (
          <RoleForm source={source} initial={emptyRoleDraft()} existing={existing} onClose={onClose} onSaved={onSaved} />
        ) : detail.isPending ? (
          <Loading />
        ) : detail.isError ? (
          <div className="px-4">
            <ErrorState error={detail.error} onRetry={() => void detail.refetch()} />
          </div>
        ) : readOnly ? (
          <RoleView role={detail.data} onClose={onClose} />
        ) : (
          <RoleForm source={source} key={detail.dataUpdatedAt} initial={roleDraftOf(detail.data)} type={detail.data.type} existing={existing} onClose={onClose} onSaved={onSaved} />
        )}
      </SheetContent>
    </Sheet>
  );
}

/** Resource × verb grid of labelled checkboxes; read-only when `onChange` is absent. */
function ActionGrid({ actions, onChange, invalid }: { actions: string[]; onChange?: (actions: string[]) => void; invalid?: string }) {
  const { t } = useI18n();
  const other = actions.filter((a) => !actionOf(a));
  return (
    <section aria-labelledby="role-actions" className="flex flex-col gap-2">
      <h3 id="role-actions" className="text-sm font-medium">
        {t("roles.field.actions")}
      </h3>
      <div className="overflow-x-auto rounded-md border">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t("roles.grid.resource")}</TableHead>
              {GRID_VERBS.map((v) => (
                <TableHead key={v} className="text-center">
                  {t(VERB_KEYS[v])}
                </TableHead>
              ))}
            </TableRow>
          </TableHeader>
          <TableBody>
            {RESOURCES.map((r) => (
              <TableRow key={r}>
                <TableHead scope="row" className="font-medium">
                  {t(RESOURCE_KEYS[r])}
                </TableHead>
                {GRID_VERBS.map((v) => {
                  const action = ACTION_NAMES[r][v];
                  return (
                    <TableCell key={v} className="text-center">
                      {action ? (
                        <Checkbox
                          aria-label={t("roles.grid.cell", { verb: t(VERB_KEYS[v]), resource: t(RESOURCE_KEYS[r]) })}
                          checked={actions.includes(action)}
                          disabled={!onChange}
                          onCheckedChange={(on) => onChange?.(toggleRoleAction(actions, r, v, on === true))}
                        />
                      ) : (
                        <span className="text-muted-foreground">
                          <span aria-hidden="true">—</span>
                          <span className="sr-only">{t("roles.grid.none")}</span>
                        </span>
                      )}
                    </TableCell>
                  );
                })}
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>
      <p className="text-xs text-muted-foreground">{t("roles.grid.hint")}</p>
      {other.length ? (
        <div className="flex flex-col gap-1">
          <p className="text-sm">{t("roles.other")}</p>
          <ul aria-label={t("roles.other")} className="flex flex-wrap gap-1">
            {other.map((a) => (
              <li key={a}>
                <Badge variant="outline" className="font-mono">
                  {a}
                </Badge>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
      {invalid ? (
        <p role="alert" className="text-sm text-destructive">
          {invalid}
        </p>
      ) : null}
    </section>
  );
}

function RoleView({ role, onClose }: { role: GlobalRole; onClose: () => void }) {
  const { t } = useI18n();
  return (
    <div className="flex flex-col gap-4 px-4 pb-4">
      <Alert role="note">
        <AlertDescription>{t("roles.predefined.note")}</AlertDescription>
      </Alert>
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-2 text-sm">
        <dt className="text-muted-foreground">{t("roles.col.description")}</dt>
        <dd>{role.description || "—"}</dd>
        <dt className="text-muted-foreground">{t("roles.col.environments")}</dt>
        <dd className="flex flex-wrap gap-1">
          {(role.environments ?? []).length
            ? role.environments!.map((e) => (
                <Badge key={e} variant="outline">
                  {e}
                </Badge>
              ))
            : "—"}
        </dd>
      </dl>
      <ActionGrid actions={roleDraftOf(role).actions} />
      <SheetFooter className="flex-row justify-end px-0">
        <Button type="button" variant="outline" onClick={onClose}>
          {t("common.close")}
        </Button>
      </SheetFooter>
    </div>
  );
}

function RoleForm({
  source,
  initial,
  type,
  existing,
  onClose,
  onSaved,
}: {
  source: RoleSource;
  initial: RoleDraft;
  /** Type of the role being edited; `undefined` = new role. */
  type?: string;
  existing: string[];
  onClose: () => void;
  onSaved: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const creating = type === undefined;
  const [draft, setDraft] = useState(initial);
  const [touched, setTouched] = useState(false);
  const [unchanged, setUnchanged] = useState(false);
  const problems = roleProblems(draft, creating, existing);
  const set = (patch: Partial<RoleDraft>) => {
    setUnchanged(false);
    setDraft((d) => ({ ...d, ...patch }));
  };
  const problem = (k: keyof typeof problems) => {
    const code = problems[k];
    return code && touched ? t(PROBLEM_KEYS[`${k}.${code}`]) : undefined;
  };

  const save = useMutation({
    mutationFn: () =>
      creating ? source.create(roleBody(draft, source.newType)) : source.update(initial.name, roleBody({ ...draft, name: initial.name }, type)),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: source.invalidate });
      onSaved(t(creating ? "roles.created" : "roles.saved", { name: creating ? draft.name.trim() : initial.name }));
      onClose();
    },
  });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (Object.keys(problems).length > 0) return;
    if (!creating && !roleChanged(initial, draft)) {
      setUnchanged(true);
      return;
    }
    save.mutate();
  };

  return (
    <form noValidate onSubmit={submit} aria-label={t("roles.form")} className="flex flex-col gap-4 px-4 pb-4">
      {creating ? (
        <TextField id="role-name" label={t("roles.field.name")} value={draft.name} onChange={(name) => set({ name })} autoComplete="off" error={problem("name")} />
      ) : null}
      <TextField id="role-description" label={t("roles.field.description")} value={draft.description} onChange={(description) => set({ description })} multiline />
      <NameChipsField
        id="role-environment"
        label={t("roles.field.environments")}
        names={draft.environments}
        onChange={(environments) => set({ environments })}
        noneText={t("roles.environment.none")}
        addLabel={t("roles.environment.add")}
        removeLabel={(environment) => t("roles.environment.remove", { environment })}
        hint={t("roles.environment.hint")}
        invalid={problem("environments")}
      />
      <ActionGrid actions={draft.actions} onChange={(actions) => set({ actions })} invalid={problem("actions")} />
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
      {touched && Object.keys(problems).length ? (
        <p role="alert" className="text-sm text-destructive">
          {t("users.problem.fix")}
        </p>
      ) : null}
      <SheetFooter className="flex-row justify-end px-0">
        <Button type="button" variant="outline" onClick={onClose}>
          {t("common.cancel")}
        </Button>
        <Button type="submit" disabled={save.isPending}>
          {save.isPending ? t("users.saving") : creating ? t("roles.create") : t("users.save")}
        </Button>
      </SheetFooter>
    </form>
  );
}
