/**
 * `/admin/permissions` (task 5.3): every permission with the resource types it
 * covers, its repositories and how many users and groups it names. The list
 * gives names only, so each permission's details are read for its row.
 * Partial name or repository search kept in `?q=`; columns sort through the
 * headers. When the access service does not serve permissions, the names come
 * from the read-only content-service list and nothing can be changed.
 */
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { MoreHorizontal, Pencil, Plus, Trash2 } from "lucide-react";
import { useMemo, useState } from "react";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router";
import { DataTable } from "@indentia/ui/ops/data";
import { PageHeading, SearchField } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@indentia/ui/primitives/dropdown-menu";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { queries } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { DeletePermissionDialog } from "./DeletePermissionDialog";
import { TYPE_KEYS } from "./labels";
import { buildPermissionRow, matchesPermission, type PermissionRow } from "./model";
import { PERMISSIONS_LIST } from "./PermissionEditorPage";

const dash = <span className="text-muted-foreground">—</span>;
const count = (n: number | undefined) => (n === undefined ? dash : <span className="tabular-nums">{n}</span>);

export function PermissionsPage() {
  const { t } = useI18n();
  const client = useQueryClient();
  const location = useLocation();
  const navigate = useNavigate();
  const [project] = useProjectScope();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const list = useQuery(queries.permissionList());
  const readOnly = list.data?.readOnly === true;
  const names = list.data?.names ?? [];
  const details = useQueries({ queries: readOnly ? [] : names.map((name) => queries.permission(name)) });
  const rows = names.map((name, i) => buildPermissionRow(name, details[i]?.data, details[i]?.isError === true));
  const shown = rows.filter((r) => matchesPermission(r, q));
  const failedCount = rows.filter((r) => r.failed).length;
  const [deleting, setDeleting] = useState<string>();
  const [status, setStatus] = useState(() => (location.state as { done?: string } | null)?.done ?? "");

  const editUrl = (name: string) => withScope(`${PERMISSIONS_LIST}/${encodeURIComponent(name)}`, project);

  function setQ(value: string) {
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (value) p.set("q", value);
        else p.delete("q");
        return p;
      },
      { replace: true },
    );
  }

  // Stable columns: rebuilding them remounts the cells while the details load (UI-GAPS 5.2).
  const columns = useMemo<ColumnDef<PermissionRow, unknown>[]>(
    () => [
      {
        id: "name",
        accessorKey: "name",
        header: t("perms.col.name"),
        cell: ({ row }) =>
          readOnly ? (
            <span className="font-medium">{row.original.name}</span>
          ) : (
            <Link className="font-medium underline-offset-4 hover:underline" to={editUrl(row.original.name)}>
              {row.original.name}
            </Link>
          ),
      },
      {
        id: "types",
        accessorFn: (r) => r.types.join(","),
        header: t("perms.col.resources"),
        cell: ({ row }) =>
          row.original.failed ? (
            <span className="text-destructive">{t("groups.row.failed")}</span>
          ) : row.original.types.length ? (
            <span className="flex flex-wrap gap-1">
              {row.original.types.map((type) => (
                <Badge key={type} variant="secondary">
                  {t(TYPE_KEYS[type])}
                </Badge>
              ))}
            </span>
          ) : (
            dash
          ),
      },
      {
        id: "repositories",
        accessorFn: (r) => r.repositories.join(", "),
        header: t("perms.col.repositories"),
        cell: ({ row }) => (row.original.repositories.length ? <span className="text-sm">{row.original.repositories.join(", ")}</span> : dash),
      },
      { id: "users", accessorFn: (r) => r.users ?? -1, header: t("perms.col.users"), cell: ({ row }) => count(row.original.users) },
      { id: "groups", accessorFn: (r) => r.groups ?? -1, header: t("perms.col.groups"), cell: ({ row }) => count(row.original.groups) },
      ...(readOnly
        ? []
        : [
            {
              id: "actions",
              enableSorting: false,
              header: () => <span className="sr-only">{t("users.col.actions")}</span>,
              cell: ({ row }) => (
                <DropdownMenu modal={false}>
                  <DropdownMenuTrigger asChild>
                    <Button type="button" variant="ghost" size="icon" aria-label={t("users.actions", { name: row.original.name })}>
                      <MoreHorizontal aria-hidden="true" />
                    </Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end">
                    <DropdownMenuItem onSelect={() => navigate(editUrl(row.original.name))}>
                      <Pencil aria-hidden="true" />
                      {t("users.action.edit")}
                    </DropdownMenuItem>
                    <DropdownMenuSeparator />
                    <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(row.original.name)}>
                      <Trash2 aria-hidden="true" />
                      {t("users.action.delete")}
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>
              ),
            } satisfies ColumnDef<PermissionRow, unknown>,
          ]),
    ],
    // eslint-disable-next-line react-hooks/exhaustive-deps -- editUrl only depends on the project
    [t, readOnly, project, navigate],
  );

  const newButton = readOnly ? undefined : (
    <Button asChild>
      <Link to={withScope(`${PERMISSIONS_LIST}/new`, project)}>
        <Plus aria-hidden="true" />
        {t("perms.new")}
      </Link>
    </Button>
  );

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (rows.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("perms.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("perms.empty.description")}</EmptyDescription>
        </EmptyHeader>
        {newButton ? <EmptyContent>{newButton}</EmptyContent> : null}
      </Empty>
    );
  } else if (shown.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("perms.noMatch.title")}</EmptyTitle>
          <EmptyDescription>{t("perms.noMatch.description", { q: q.trim() })}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" size="sm" onClick={() => setQ("")}>
            {t("users.search.clear")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else {
    body = (
      <section aria-label={t("perms.list")}>
        <DataTable columns={columns} data={shown} getRowId={(r) => r.name} maxHeight="70vh" emptyLabel={t("perms.noMatch.title")} />
      </section>
    );
  }

  return (
    <section className="flex flex-col gap-4">
      <PageHeading title={t("perms.title")} description={t("perms.description")} actions={newButton} />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      {readOnly ? (
        <Alert role="note">
          <AlertDescription>{t("perms.readOnly")}</AlertDescription>
        </Alert>
      ) : null}
      <div className="flex flex-wrap items-center gap-3">
        <SearchField
          id="perms-q"
          label={t("perms.search")}
          placeholder={t("perms.search.placeholder")}
          value={q}
          onChange={(e) => setQ(e.target.value)}
          className="min-w-64 flex-1"
        />
        {list.isSuccess ? (
          <span className="text-xs text-muted-foreground" aria-live="polite">
            {q.trim() ? t("perms.count.filtered", { shown: shown.length, total: rows.length }) : t("perms.count", { total: rows.length })}
          </span>
        ) : null}
      </div>
      {failedCount > 0 ? (
        <Alert role="note">
          <AlertDescription className="flex flex-wrap items-center gap-2">
            {t("perms.details.failed", { count: failedCount })}
            <Button variant="outline" size="sm" onClick={() => void client.invalidateQueries({ queryKey: ["permission-admin", "detail"] })}>
              {t("common.retry")}
            </Button>
          </AlertDescription>
        </Alert>
      ) : null}
      {body}
      {deleting ? (
        <DeletePermissionDialog
          name={deleting}
          onClose={() => setDeleting(undefined)}
          onDeleted={(m) => {
            setStatus(m);
            setDeleting(undefined);
          }}
        />
      ) : null}
    </section>
  );
}
