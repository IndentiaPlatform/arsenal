/**
 * Roles tab of `/admin/projects/:key/roles` (task 6.2): **Project roles**
 * (the project's own, created, changed and deleted here) and **Global roles**
 * (predefined, admin and custom global roles every project shares; read-only
 * here). Both come from `GET /access/api/v1/projects/{key}/roles`; the
 * drawer and delete dialog are the global role ones (`roles/`) pointed at
 * the project.
 */
import { useQuery } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { useMemo, useState } from "react";
import { DataTable } from "@indentia/ui/ops/data";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { queries } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { buildRoleRow, type RoleRow } from "../roles/model";
import { RoleSheet } from "../roles/RoleSheet";
import { DeleteRoleDialog, useRoleColumns } from "../roles/RoleTable";
import { projectRoleSource } from "../roles/source";
import { roleScope, type ProjectRoleScope } from "./members";

const SCOPES: ProjectRoleScope[] = ["project", "global"];

/** Type badge of a role in a project. */
function typeLabel(r: RoleRow): { key: MessageKey; strong: boolean } {
  const type = r.type.toUpperCase();
  if (type === "CUSTOM") return { key: "projectRoles.type.project", strong: true };
  if (type === "ADMIN") return { key: "projectRoles.type.admin", strong: false };
  if (type.startsWith("CUSTOM")) return { key: "projectRoles.type.customGlobal", strong: false };
  return { key: "roles.kind.predefined", strong: false };
}
const editable = (r: RoleRow) => roleScope(r.type) === "project";

export function ProjectRoles({ projectKey }: { projectKey: string }) {
  const { t } = useI18n();
  const source = useMemo(() => projectRoleSource(projectKey), [projectKey]);
  const list = useQuery(queries.projectRoleList(projectKey));
  const rows = useMemo(() => (list.data ?? []).map(buildRoleRow), [list.data]);
  const [scope, setScope] = useState<ProjectRoleScope>("project");
  const [editing, setEditing] = useState<{ name?: string }>();
  const [deleting, setDeleting] = useState<string>();
  const [status, setStatus] = useState("");
  const columns = useRoleColumns({ open: (name) => setEditing({ name }), remove: setDeleting, editable, typeLabel });

  const newButton = (
    <Button type="button" onClick={() => setEditing({})}>
      <Plus aria-hidden="true" />
      {t("projectRoles.new")}
    </Button>
  );

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else {
    body = (
      <Tabs value={scope} onValueChange={(v) => setScope(v as ProjectRoleScope)}>
        <TabsList variant="line" aria-label={t("projectRoles.tabs")}>
          {SCOPES.map((k) => (
            <TabsTrigger key={k} value={k}>
              {t(`projectRoles.tab.${k}` as MessageKey)}
              <Badge variant="secondary" className="ml-1 tabular-nums">
                {rows.filter((r) => roleScope(r.type) === k).length}
              </Badge>
            </TabsTrigger>
          ))}
        </TabsList>
        {SCOPES.map((k) => {
          const shown = rows.filter((r) => roleScope(r.type) === k);
          return (
            <TabsContent key={k} value={k} className="flex flex-col gap-3 pt-4">
              <p className="text-sm text-muted-foreground">{t(`projectRoles.tab.${k}.hint` as MessageKey)}</p>
              {shown.length === 0 ? (
                <Empty className="border">
                  <EmptyHeader>
                    <EmptyTitle>{t(`projectRoles.empty.${k}` as MessageKey)}</EmptyTitle>
                    <EmptyDescription>{t(`projectRoles.empty.${k}.hint` as MessageKey)}</EmptyDescription>
                  </EmptyHeader>
                  {k === "project" ? <EmptyContent>{newButton}</EmptyContent> : null}
                </Empty>
              ) : (
                <section aria-label={t(`projectRoles.list.${k}` as MessageKey)}>
                  <DataTable columns={columns} data={shown} getRowId={(r) => r.name} maxHeight="70vh" emptyLabel={t("roles.noMatch.title")} />
                </section>
              )}
            </TabsContent>
          );
        })}
      </Tabs>
    );
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex justify-end">{newButton}</div>
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      {body}
      {editing ? (
        <RoleSheet
          source={source}
          name={editing.name}
          existing={rows.map((r) => r.name)}
          onClose={() => setEditing(undefined)}
          onSaved={(message) => {
            setStatus(message);
            setScope("project");
          }}
        />
      ) : null}
      {deleting ? (
        <DeleteRoleDialog
          source={source}
          name={deleting}
          onClose={() => setDeleting(undefined)}
          onDeleted={(name) => {
            setStatus(t("roles.deleted", { name }));
            setDeleting(undefined);
          }}
        />
      ) : null}
    </div>
  );
}
