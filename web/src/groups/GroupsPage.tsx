/**
 * `/admin/groups` (task 5.2): every group with name, description, auto-join,
 * administrator privileges, internal or external source and member count. The
 * list call gives names only, so each group's details are read for its row; a
 * row whose details fail says so. Partial name or description search kept in
 * `?q=`; columns sort through the table headers. New group and Edit open a
 * drawer (`GroupSheet`) with members and the permissions naming the group.
 */
import { useMutation, useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { MoreHorizontal, Pencil, Plus, Trash2 } from "lucide-react";
import { useCallback, useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import { DataTable } from "@indentia/ui/ops/data";
import { PageHeading, SearchField } from "@indentia/ui/ops/shell";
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
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@indentia/ui/primitives/dropdown-menu";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { groups, queries } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { messageOf } from "../users/UserSheet";
import { buildGroupRow, matchesGroup, type GroupRow } from "./model";
import { GroupSheet } from "./GroupSheet";

const dash = <span className="text-muted-foreground">—</span>;

export function GroupsPage() {
  const { t } = useI18n();
  const client = useQueryClient();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const list = useQuery(queries.groupList());
  const details = useQueries({ queries: (list.data ?? []).map((name) => queries.group(name)) });
  // Cheap to derive; `useQueries` gives a new array every render anyway.
  const rows = (list.data ?? []).map((name, i) => buildGroupRow(name, details[i]?.data, details[i]?.isError === true));
  const shown = rows.filter((r) => matchesGroup(r, q));
  const failedCount = rows.filter((r) => r.failed).length;

  const [editing, setEditing] = useState<{ name?: string }>();
  const [deleting, setDeleting] = useState<string>();
  const [status, setStatus] = useState("");

  const remove = useMutation({
    mutationFn: (name: string) => groups.remove(name),
    onSuccess: (_r, name) => {
      setStatus(t("groups.deleted", { name }));
      setDeleting(undefined);
      client.removeQueries({ queryKey: queries.keys.group(name) });
    },
    onSettled: () => client.invalidateQueries({ queryKey: queries.keys.groupList }),
  });
  const resetRemoval = remove.reset;
  const askDelete = useCallback((name: string) => {
    resetRemoval();
    setDeleting(name);
  }, [resetRemoval,setDeleting]);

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

  // Stable columns: rebuilding them remounts the cells while the details load.
  const columns = useMemo<ColumnDef<GroupRow, unknown>[]>(
    () => [
    {
      id: "name",
      accessorKey: "name",
      header: t("groups.col.name"),
      cell: ({ row }) => (
        <Button variant="link" className="h-auto p-0 font-medium" onClick={() => setEditing({ name: row.original.name })}>
          {row.original.name}
        </Button>
      ),
    },
    {
      id: "description",
      accessorKey: "description",
      header: t("groups.col.description"),
      cell: ({ row }) =>
        row.original.failed ? <span className="text-destructive">{t("groups.row.failed")}</span> : row.original.description || dash,
    },
    {
      id: "autoJoin",
      accessorFn: (r) => (r.autoJoin ? 1 : 0),
      header: t("groups.col.autoJoin"),
      cell: ({ row }) => (row.original.autoJoin ? <Badge variant="secondary">{t("groups.autoJoin")}</Badge> : dash),
    },
    {
      id: "admin",
      accessorFn: (r) => (r.admin ? 1 : 0),
      header: t("groups.col.admin"),
      cell: ({ row }) => (row.original.admin ? <Badge>{t("users.admin")}</Badge> : dash),
    },
    {
      id: "source",
      accessorFn: (r) => r.externalRealm,
      header: t("groups.col.source"),
      cell: ({ row }) =>
        row.original.externalRealm ? (
          <Badge variant="outline">{t("groups.external", { realm: row.original.externalRealm })}</Badge>
        ) : (
          <span className="text-muted-foreground">{t("groups.internal")}</span>
        ),
    },
    {
      id: "members",
      accessorFn: (r) => r.members ?? -1,
      header: t("groups.col.members"),
      cell: ({ row }) => (row.original.members === undefined ? dash : <span className="tabular-nums">{row.original.members}</span>),
    },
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
            <DropdownMenuItem onSelect={() => setEditing({ name: row.original.name })}>
              <Pencil aria-hidden="true" />
              {t("users.action.edit")}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem variant="destructive" onSelect={() => askDelete(row.original.name)}>
              <Trash2 aria-hidden="true" />
              {t("users.action.delete")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      ),
    },
    ],
    [t, askDelete,setEditing],
  );

  const newButton = (
    <Button type="button" onClick={() => setEditing({})}>
      <Plus aria-hidden="true" />
      {t("groups.new")}
    </Button>
  );

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (rows.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("groups.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("groups.empty.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{newButton}</EmptyContent>
      </Empty>
    );
  } else if (shown.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("groups.noMatch.title")}</EmptyTitle>
          <EmptyDescription>{t("groups.noMatch.description", { q: q.trim() })}</EmptyDescription>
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
      <section aria-label={t("groups.list")}>
        <DataTable columns={columns} data={shown} getRowId={(r) => r.name} maxHeight="70vh" emptyLabel={t("groups.noMatch.title")} />
      </section>
    );
  }

  return (
    <section className="flex flex-col gap-4">
      <PageHeading title={t("groups.title")} description={t("groups.description")} actions={newButton} />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      <div className="flex flex-wrap items-center gap-3">
        <SearchField
          id="groups-q"
          label={t("groups.search")}
          placeholder={t("groups.search.placeholder")}
          value={q}
          onChange={(e) => setQ(e.target.value)}
          className="min-w-64 flex-1"
        />
        {list.isSuccess ? (
          <span className="text-xs text-muted-foreground" aria-live="polite">
            {q.trim() ? t("groups.count.filtered", { shown: shown.length, total: rows.length }) : t("groups.count", { total: rows.length })}
          </span>
        ) : null}
      </div>
      {failedCount > 0 ? (
        <Alert role="note">
          <AlertDescription className="flex flex-wrap items-center gap-2">
            {t("groups.details.failed", { count: failedCount })}
            <Button variant="outline" size="sm" onClick={() => void client.invalidateQueries({ queryKey: ["groups", "detail"] })}>
              {t("common.retry")}
            </Button>
          </AlertDescription>
        </Alert>
      ) : null}
      {body}
      {editing ? <GroupSheet name={editing.name} onClose={() => setEditing(undefined)} onSaved={setStatus} /> : null}
      {deleting ? (
        <AlertDialog open onOpenChange={(o) => (o ? null : setDeleting(undefined))}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>{t("groups.delete.title", { name: deleting })}</AlertDialogTitle>
              <AlertDialogDescription>{t("groups.delete.hint")}</AlertDialogDescription>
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
                  // Stay open until the server answered, so a refusal can be shown.
                  e.preventDefault();
                  remove.mutate(deleting);
                }}
              >
                {t("users.action.delete")}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      ) : null}
    </section>
  );
}
