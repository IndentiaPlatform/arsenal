/**
 * `/admin/users` (task 5.1): every user with name, e-mail, realm, admin and
 * status (locked, password expired, disabled). Partial name or e-mail search
 * kept in `?q=`; columns sort through the table headers. New user and Edit
 * open a drawer (`UserSheet`). Row actions: Edit, Unlock (locked users),
 * Expire password, Delete; several users can be deleted at once. Page
 * actions: Unlock all users, Expire / Unexpire all passwords.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { ChevronDown, KeyRound, LockOpen, MoreHorizontal, Pencil, Plus, Trash2, UserPlus } from "lucide-react";
import { useMemo, useState } from "react";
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
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@indentia/ui/primitives/dropdown-menu";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { queries, users } from "../api";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { buildUserRows, matchesUser, type UserRow, type UserState } from "./model";
import { messageOf, UserSheet } from "./UserSheet";

const STATE_KEYS: Record<UserState, MessageKey> = {
  locked: "users.state.locked",
  expired: "users.state.expired",
  disabled: "users.state.disabled",
};

/** A confirmed action: its texts and what it does; resolves to the status line. */
type Pending = { title: string; description: string; confirm: string; destructive?: boolean; list?: string[]; run: () => Promise<string> };

export function UsersPage() {
  const { t } = useI18n();
  const client = useQueryClient();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const me = useQuery(queries.me());
  const list = useQuery(queries.userList());
  // Locked state is extra: the table does not wait for it or fail on it.
  const locked = useQuery(queries.lockedUsers());
  const rows = useMemo(() => buildUserRows(list.data ?? [], locked.data ?? []), [list.data, locked.data]);
  const shown = useMemo(() => rows.filter((r) => matchesUser(r, q)), [rows, q]);

  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [editing, setEditing] = useState<{ name?: string }>();
  const [pending, setPending] = useState<Pending>();
  const [status, setStatus] = useState("");
  const [actionError, setActionError] = useState<string>();
  const refresh = () => client.invalidateQueries({ queryKey: queries.keys.users });

  const act = useMutation({
    mutationFn: (p: Pending) => p.run(),
    onMutate: () => setActionError(undefined),
    onSuccess: (message) => {
      setStatus(message);
      setPending(undefined);
    },
    onSettled: () => refresh(),
  });
  const unlock = useMutation({
    mutationFn: (name: string) => users.unlock(name),
    onMutate: () => setActionError(undefined),
    onSuccess: (_r, name) => setStatus(t("users.unlocked", { name })),
    onError: (e) => setActionError(messageOf(e)),
    onSettled: () => refresh(),
  });

  const ask = (p: Pending) => {
    act.reset();
    setPending(p);
  };
  const askExpire = (name: string) =>
    ask({
      title: t("users.expire.title", { name }),
      description: t("users.expire.hint"),
      confirm: t("users.action.expire"),
      run: async () => {
        await users.expirePassword(name);
        return t("users.expired", { name });
      },
    });
  const askDelete = (names: string[]) =>
    ask({
      title: names.length === 1 ? t("users.delete.title", { name: names[0] }) : t("users.delete.titleMany", { count: names.length }),
      description: t("users.delete.hint"),
      confirm: t("users.action.delete"),
      destructive: true,
      list: names.length > 1 ? names : undefined,
      run: async () => {
        const gone: string[] = [];
        const failed: string[] = [];
        for (const name of names) {
          try {
            await users.remove(name);
            gone.push(name);
          } catch (e) {
            failed.push(`${name}: ${messageOf(e)}`);
          }
        }
        setSelected((prev) => new Set([...prev].filter((n) => !gone.includes(n))));
        if (failed.length) {
          if (gone.length) setStatus(t("users.deleted", { names: gone.join(", ") }));
          throw new Error(t("users.delete.partial", { failed: failed.join("; ") }));
        }
        return t("users.deleted", { names: gone.join(", ") });
      },
    });
  // The bulk actions this server routes (api/served.ts); the menu is hidden when it routes none.
  const bulk = {
    unlockAll: served("POST /artifactory/api/security/unlockAllUsers"),
    expireAll: served("POST /access/api/v2/users/expire_password_for_all_users"),
    unexpireAll: served("POST /access/api/v2/users/unexpire_password_for_all_users"),
  };
  const askAll = (kind: "unlockAll" | "expireAll" | "unexpireAll") =>
    ask({
      title: t(`users.${kind}.title`),
      description: t(`users.${kind}.hint`),
      confirm: t(`users.${kind}.confirm`),
      destructive: kind === "expireAll",
      run: async () => {
        await (kind === "unlockAll" ? users.unlockAll() : kind === "expireAll" ? users.expireAllPasswords() : users.unexpireAllPasswords());
        return t(`users.${kind}.done`);
      },
    });

  const shownNames = shown.map((r) => r.username);
  const shownSelected = shownNames.filter((n) => selected.has(n)).length;
  const toggle = (name: string, on: boolean) =>
    setSelected((prev) => {
      const next = new Set(prev);
      if (on) next.add(name);
      else next.delete(name);
      return next;
    });
  const self = me.data?.username;

  const columns: ColumnDef<UserRow, unknown>[] = [
    {
      id: "select",
      enableSorting: false,
      header: () => (
        <Checkbox
          aria-label={t("users.selectShown")}
          checked={shownSelected === 0 ? false : shownSelected === shownNames.length ? true : "indeterminate"}
          onCheckedChange={(v) =>
            setSelected((prev) => {
              const next = new Set(prev);
              for (const n of shownNames) {
                if (v === true && n !== self) next.add(n);
                else next.delete(n);
              }
              return next;
            })
          }
        />
      ),
      cell: ({ row }) =>
        row.original.username === self ? null : (
          <Checkbox
            aria-label={t("users.selectRow", { name: row.original.username })}
            checked={selected.has(row.original.username)}
            onCheckedChange={(v) => toggle(row.original.username, v === true)}
          />
        ),
    },
    {
      id: "username",
      accessorKey: "username",
      header: t("users.col.username"),
      cell: ({ row }) => (
        <Button variant="link" className="h-auto p-0 font-medium" onClick={() => setEditing({ name: row.original.username })}>
          {row.original.username}
        </Button>
      ),
    },
    { id: "email", accessorKey: "email", header: t("users.col.email"), cell: ({ row }) => row.original.email || "—" },
    { id: "realm", accessorKey: "realm", header: t("users.col.realm"), cell: ({ row }) => row.original.realm || "—" },
    {
      id: "admin",
      accessorFn: (r) => (r.admin ? 1 : 0),
      header: t("users.col.admin"),
      cell: ({ row }) => (row.original.admin ? <Badge>{t("users.admin")}</Badge> : <span className="text-muted-foreground">—</span>),
    },
    {
      id: "status",
      accessorFn: (r) => r.states.join(","),
      header: t("users.col.status"),
      cell: ({ row }) =>
        row.original.states.length === 0 ? (
          <span className="text-muted-foreground">{t("users.state.active")}</span>
        ) : (
          <span className="flex flex-wrap gap-1">
            {row.original.states.map((s) => (
              <Badge key={s} variant={s === "locked" ? "destructive" : "outline"}>
                {t(STATE_KEYS[s])}
              </Badge>
            ))}
          </span>
        ),
    },
    {
      id: "actions",
      enableSorting: false,
      header: () => <span className="sr-only">{t("users.col.actions")}</span>,
      cell: ({ row }) => {
        const u = row.original;
        return (
          <DropdownMenu modal={false}>
            <DropdownMenuTrigger asChild>
              <Button type="button" variant="ghost" size="icon" aria-label={t("users.actions", { name: u.username })}>
                <MoreHorizontal aria-hidden="true" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuItem onSelect={() => setEditing({ name: u.username })}>
                <Pencil aria-hidden="true" />
                {t("users.action.edit")}
              </DropdownMenuItem>
              {u.states.includes("locked") ? (
                <DropdownMenuItem disabled={unlock.isPending} onSelect={() => unlock.mutate(u.username)}>
                  <LockOpen aria-hidden="true" />
                  {t("users.action.unlock")}
                </DropdownMenuItem>
              ) : null}
              {u.states.includes("expired") ? null : (
                <DropdownMenuItem onSelect={() => askExpire(u.username)}>
                  <KeyRound aria-hidden="true" />
                  {t("users.action.expire")}
                </DropdownMenuItem>
              )}
              {u.username === self ? null : (
                <>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem variant="destructive" onSelect={() => askDelete([u.username])}>
                    <Trash2 aria-hidden="true" />
                    {t("users.action.delete")}
                  </DropdownMenuItem>
                </>
              )}
            </DropdownMenuContent>
          </DropdownMenu>
        );
      },
    },
  ];

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (rows.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("users.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("users.empty.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button onClick={() => setEditing({})}>
            <UserPlus aria-hidden="true" />
            {t("users.new")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else if (shown.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("users.noMatch.title")}</EmptyTitle>
          <EmptyDescription>{t("users.noMatch.description", { q: q.trim() })}</EmptyDescription>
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
      <section aria-label={t("users.list")}>
        <DataTable columns={columns} data={shown} getRowId={(r) => r.username} maxHeight="70vh" emptyLabel={t("users.noMatch.title")} />
      </section>
    );
  }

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

  return (
    <section className="flex flex-col gap-4">
      <PageHeading
        title={t("users.title")}
        description={t("users.description")}
        actions={
          <span className="flex gap-2">
            {Object.values(bulk).some(Boolean) ? (
              <DropdownMenu modal={false}>
                <DropdownMenuTrigger asChild>
                  <Button type="button" variant="outline">
                    {t("users.more")}
                    <ChevronDown aria-hidden="true" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  {bulk.unlockAll ? (
                    <DropdownMenuItem onSelect={() => askAll("unlockAll")}>
                      <LockOpen aria-hidden="true" />
                      {t("users.unlockAll.confirm")}
                    </DropdownMenuItem>
                  ) : null}
                  {bulk.expireAll ? (
                    <DropdownMenuItem onSelect={() => askAll("expireAll")}>
                      <KeyRound aria-hidden="true" />
                      {t("users.expireAll.confirm")}
                    </DropdownMenuItem>
                  ) : null}
                  {bulk.unexpireAll ? (
                    <DropdownMenuItem onSelect={() => askAll("unexpireAll")}>
                      <KeyRound aria-hidden="true" />
                      {t("users.unexpireAll.confirm")}
                    </DropdownMenuItem>
                  ) : null}
                </DropdownMenuContent>
              </DropdownMenu>
            ) : null}
            <Button type="button" onClick={() => setEditing({})}>
              <Plus aria-hidden="true" />
              {t("users.new")}
            </Button>
          </span>
        }
      />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      {actionError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{actionError}</AlertDescription>
        </Alert>
      ) : null}
      <div className="flex flex-wrap items-center gap-3">
        <SearchField
          id="users-q"
          label={t("users.search")}
          placeholder={t("users.search.placeholder")}
          value={q}
          onChange={(e) => setQ(e.target.value)}
          className="min-w-64 flex-1"
        />
        {selected.size > 0 ? (
          <Button variant="destructive" size="sm" onClick={() => askDelete([...selected].sort())}>
            <Trash2 aria-hidden="true" />
            {t("users.deleteSelected", { count: selected.size })}
          </Button>
        ) : null}
        {list.isSuccess ? (
          <span className="text-xs text-muted-foreground" aria-live="polite">
            {q.trim() ? t("users.count.filtered", { shown: shown.length, total: rows.length }) : t("users.count", { total: rows.length })}
          </span>
        ) : null}
      </div>
      {locked.isError && list.isSuccess ? (
        <Alert role="note">
          <AlertDescription>{t("users.locked.unavailable")}</AlertDescription>
        </Alert>
      ) : null}
      {body}
      {editing ? <UserSheet name={editing.name} onClose={() => setEditing(undefined)} onSaved={setStatus} /> : null}
      {pending ? (
        <AlertDialog open onOpenChange={(o) => (o ? null : setPending(undefined))}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>{pending.title}</AlertDialogTitle>
              <AlertDialogDescription>{pending.description}</AlertDialogDescription>
            </AlertDialogHeader>
            {pending.list ? (
              <ul aria-label={t("users.delete.list")} className="max-h-48 list-disc overflow-auto pl-6 font-mono text-sm">
                {pending.list.map((n) => (
                  <li key={n}>{n}</li>
                ))}
              </ul>
            ) : null}
            {act.isError ? (
              <Alert variant="destructive" role="alert">
                <AlertDescription>{messageOf(act.error)}</AlertDescription>
              </Alert>
            ) : null}
            <AlertDialogFooter>
              <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
              <AlertDialogAction
                variant={pending.destructive ? "destructive" : "default"}
                disabled={act.isPending}
                onClick={(e) => {
                  // Stay open until the server answered, so an error can be shown.
                  e.preventDefault();
                  act.mutate(pending);
                }}
              >
                {pending.confirm}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      ) : null}
    </section>
  );
}
