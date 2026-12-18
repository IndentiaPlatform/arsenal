/**
 * Members tab of `/admin/projects/:key/members` (task 6.2): the project's
 * users and groups with their project roles, a kind filter and a partial
 * name or role search (`?q=`). **Add members** picks users, groups and
 * roles; a row's menu edits its roles or removes it (confirmed).
 */
import { useQueries } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { MoreHorizontal, Pencil, Trash2, User, UserPlus, Users } from "lucide-react";
import { useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import { DataTable } from "@indentia/ui/ops/data";
import { SearchField } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@indentia/ui/primitives/dropdown-menu";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { queries } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { AddMembersDialog, EditMemberDialog, KIND_LABEL, RemoveMemberDialog } from "./MemberDialogs";
import { matchesMember, memberRows, type MemberFilter, type MemberRow } from "./members";

const rowId = (m: MemberRow) => `${m.kind}:${m.name}`;

export function ProjectMembers({ projectKey }: { projectKey: string }) {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const [kind, setKind] = useState<MemberFilter["kind"]>("all");
  const [users, groups] = useQueries({ queries: [queries.projectMembers(projectKey, "users"), queries.projectMembers(projectKey, "groups")] });
  const rows = useMemo(() => memberRows(users.data ?? [], groups.data ?? []), [users.data, groups.data]);
  const shown = rows.filter((r) => matchesMember(r, { kind, query: q }));
  const filtered = Boolean(q.trim()) || kind !== "all";

  const [adding, setAdding] = useState(false);
  const [editing, setEditing] = useState<MemberRow>();
  const [removing, setRemoving] = useState<MemberRow>();
  const [status, setStatus] = useState("");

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

  const columns = useMemo<ColumnDef<MemberRow, unknown>[]>(
    () => [
      {
        id: "name",
        accessorKey: "name",
        header: t("projectMembers.col.name"),
        cell: ({ row }) => (
          <span className="flex items-center gap-2 font-medium">
            {row.original.kind === "users" ? <User aria-hidden="true" className="size-4" /> : <Users aria-hidden="true" className="size-4" />}
            {row.original.name}
          </span>
        ),
      },
      {
        id: "kind",
        accessorKey: "kind",
        header: t("projectMembers.col.kind"),
        cell: ({ row }) => <Badge variant="outline">{t(KIND_LABEL[row.original.kind])}</Badge>,
      },
      {
        id: "roles",
        accessorFn: (r) => r.roles.join(","),
        header: t("projectMembers.col.roles"),
        cell: ({ row }) =>
          row.original.roles.length ? (
            <span className="flex flex-wrap gap-1 whitespace-normal">
              {row.original.roles.map((r) => (
                <Badge key={r} variant="secondary">
                  {r}
                </Badge>
              ))}
            </span>
          ) : (
            <span className="text-muted-foreground">—</span>
          ),
      },
      {
        id: "menu",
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
              <DropdownMenuItem onSelect={() => setEditing(row.original)}>
                <Pencil aria-hidden="true" />
                {t("projectMembers.action.edit")}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem variant="destructive" onSelect={() => setRemoving(row.original)}>
                <Trash2 aria-hidden="true" />
                {t("projectMembers.action.remove")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        ),
      },
    ],
    [t],
  );

  const addButton = (
    <Button type="button" onClick={() => setAdding(true)}>
      <UserPlus aria-hidden="true" />
      {t("projectMembers.add.open")}
    </Button>
  );

  let body;
  if (users.isPending || groups.isPending) body = <Loading />;
  else if (users.isError || groups.isError) {
    body = (
      <ErrorState
        error={users.error ?? groups.error}
        onRetry={() => {
          if (users.isError) void users.refetch();
          if (groups.isError) void groups.refetch();
        }}
      />
    );
  } else if (rows.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("projectMembers.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("projectMembers.empty.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{addButton}</EmptyContent>
      </Empty>
    );
  } else if (shown.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("projectMembers.noMatch.title")}</EmptyTitle>
          <EmptyDescription>{t("projectMembers.noMatch.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button
            variant="outline"
            size="sm"
            onClick={() => {
              setQ("");
              setKind("all");
            }}
          >
            {t("roles.filters.clear")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else {
    body = (
      <section aria-label={t("projectMembers.list")}>
        <DataTable columns={columns} data={shown} getRowId={rowId} maxHeight="70vh" emptyLabel={t("projectMembers.noMatch.title")} />
      </section>
    );
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-end gap-3">
        <SearchField
          id="members-q"
          label={t("projectMembers.search")}
          placeholder={t("projectMembers.search.placeholder")}
          value={q}
          onChange={(e) => setQ(e.target.value)}
          className="min-w-64 flex-1"
        />
        <div className="flex flex-col gap-1">
          <Label htmlFor="members-kind">{t("projectMembers.filter.kind")}</Label>
          <NativeSelect id="members-kind" value={kind} onChange={(e) => setKind(e.target.value as MemberFilter["kind"])}>
            <NativeSelectOption value="all">{t("projectMembers.filter.all")}</NativeSelectOption>
            <NativeSelectOption value="users">{t("projectMembers.filter.users")}</NativeSelectOption>
            <NativeSelectOption value="groups">{t("projectMembers.filter.groups")}</NativeSelectOption>
          </NativeSelect>
        </div>
        {users.isSuccess && groups.isSuccess ? (
          <span className="text-xs text-muted-foreground" aria-live="polite">
            {filtered ? t("projectMembers.count.filtered", { shown: shown.length, total: rows.length }) : t("projectMembers.count", { total: rows.length })}
          </span>
        ) : null}
        <div className="ml-auto">{addButton}</div>
      </div>
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      {body}
      {adding ? <AddMembersDialog projectKey={projectKey} current={rows} onClose={() => setAdding(false)} onAdded={setStatus} /> : null}
      {editing ? <EditMemberDialog projectKey={projectKey} member={editing} onClose={() => setEditing(undefined)} onSaved={setStatus} /> : null}
      {removing ? (
        <RemoveMemberDialog
          projectKey={projectKey}
          member={removing}
          onClose={() => setRemoving(undefined)}
          onRemoved={(message) => {
            setStatus(message);
            setRemoving(undefined);
          }}
        />
      ) : null}
    </div>
  );
}
