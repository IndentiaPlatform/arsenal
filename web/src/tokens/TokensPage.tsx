/**
 * Access tokens (task 5.4). `/admin/tokens`: every token with subject,
 * description, scope, project and role, issued, expiry and last use; search in
 * `?q=`, sorting through the headers; revoke one or many (confirmed), revoke
 * by value, and Generate token (`GenerateTokenDialog`). `/tokens` sends admins
 * here and shows other users their own tokens, which they may revoke.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Bot, KeyRound, Plus, Trash2 } from "lucide-react";
import { useMemo, useState } from "react";
import { Navigate, useLocation, useSearchParams } from "react-router";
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
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Textarea } from "@indentia/ui/primitives/textarea";
import { access, queries } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { messageOf } from "../users/UserSheet";
import { HarborRobotsDialog } from "./HarborRobotsDialog";
import { GenerateTokenDialog } from "./GenerateTokenDialog";
import { buildTokenRows, matchesToken, type ScopeKind, type TokenRow } from "./model";

const SCOPE_KEYS: Record<ScopeKind, MessageKey> = {
  user: "tokens.scope.user",
  admin: "tokens.scope.admin",
  groups: "tokens.scope.groups",
  role: "tokens.scope.role",
  other: "tokens.scope.other",
};

/** `/tokens`: admins go to the administration page, others see their own tokens. */
export function TokensRoute() {
  const { search } = useLocation();
  const me = useQuery(queries.me());
  if (me.isPending) return <Loading />;
  if (me.data?.is_admin) return <Navigate replace to={`/admin/tokens${search}`} />;
  return <TokensPage admin={false} />;
}

type Pending = { ids: string[] } | { byValue: true };

export function TokensPage({ admin = true }: { admin?: boolean }) {
  const { t, locale } = useI18n();
  const client = useQueryClient();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const me = useQuery(queries.me()).data;
  const canManageRobots = admin && me?.is_admin && me.runtime !== "indentiadb";
  const [robotsOpen, setRobotsOpen] = useState(false);
  const list = useQuery(queries.tokens());
  const rows = useMemo(() => buildTokenRows(list.data ?? []), [list.data]);
  const shown = useMemo(() => rows.filter((r) => matchesToken(r, q)), [rows, q]);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [pending, setPending] = useState<Pending>();
  const [generating, setGenerating] = useState(false);
  const [tokenValue, setTokenValue] = useState("");
  const [status, setStatus] = useState("");
  // Expiry is judged against when the list was read, which keeps rendering pure.
  const now = list.dataUpdatedAt / 1000;

  const fmt = (epoch?: number) => (epoch ? new Date(epoch * 1000).toLocaleString(locale === "nl" ? "nl-NL" : "en-GB") : "");

  const revoke = useMutation({
    mutationFn: async (p: Pending): Promise<string> => {
      if ("byValue" in p) {
        await access.revokeTokenByValue(tokenValue.trim());
        return t("tokens.revokedByValue");
      }
      const gone: string[] = [];
      const failed: string[] = [];
      for (const id of p.ids) {
        try {
          await access.revokeToken(id);
          gone.push(id);
        } catch (e) {
          failed.push(`${id}: ${messageOf(e)}`);
        }
      }
      setSelected((prev) => new Set([...prev].filter((id) => !gone.includes(id))));
      if (failed.length) {
        if (gone.length) setStatus(t("tokens.revoked", { ids: gone.join(", ") }));
        throw new Error(t("tokens.revoke.partial", { failed: failed.join("; ") }));
      }
      return t("tokens.revoked", { ids: gone.join(", ") });
    },
    onSuccess: (message) => {
      setStatus(message);
      setPending(undefined);
    },
    onSettled: () => client.invalidateQueries({ queryKey: queries.keys.tokens }),
  });

  const ask = (p: Pending) => {
    revoke.reset();
    setTokenValue("");
    setPending(p);
  };

  const shownIds = shown.map((r) => r.id);
  const shownSelected = shownIds.filter((id) => selected.has(id)).length;
  const toggle = (id: string, on: boolean) =>
    setSelected((prev) => {
      const next = new Set(prev);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });

  const columns: ColumnDef<TokenRow, unknown>[] = [
    ...(admin
      ? [
          {
            id: "select",
            enableSorting: false,
            header: () => (
              <Checkbox
                aria-label={t("tokens.selectShown")}
                checked={shownSelected === 0 ? false : shownSelected === shownIds.length ? true : "indeterminate"}
                onCheckedChange={(v) =>
                  setSelected((prev) => {
                    const next = new Set(prev);
                    for (const id of shownIds) {
                      if (v === true) next.add(id);
                      else next.delete(id);
                    }
                    return next;
                  })
                }
              />
            ),
            cell: ({ row }) => (
              <Checkbox
                aria-label={t("tokens.selectRow", { id: row.original.id })}
                checked={selected.has(row.original.id)}
                onCheckedChange={(v) => toggle(row.original.id, v === true)}
              />
            ),
          } satisfies ColumnDef<TokenRow, unknown>,
        ]
      : []),
    {
      id: "subject",
      accessorKey: "name",
      header: t("tokens.col.subject"),
      cell: ({ row }) => (
        <span className="flex flex-col">
          <span className="font-medium" title={row.original.subject}>
            {row.original.name}
          </span>
          <span className="font-mono text-[11px] text-muted-foreground">{row.original.id}</span>
        </span>
      ),
    },
    {
      id: "description",
      accessorKey: "description",
      header: t("tokens.col.description"),
      cell: ({ row }) => row.original.description || <span className="text-muted-foreground">—</span>,
    },
    {
      id: "scope",
      accessorFn: (r) => r.scope.kind,
      header: t("tokens.col.scope"),
      cell: ({ row }) => {
        const s = row.original.scope;
        return (
          <span className="flex flex-wrap items-center gap-1" title={s.raw}>
            <Badge variant={s.kind === "admin" ? "default" : "outline"}>{t(SCOPE_KEYS[s.kind])}</Badge>
            {s.kind === "groups" ? <span className="text-xs">{s.groups?.join(", ")}</span> : null}
            {s.kind === "other" ? <span className="font-mono text-xs">{s.raw}</span> : null}
            {row.original.refreshable ? <Badge variant="secondary">{t("tokens.refreshable")}</Badge> : null}
          </span>
        );
      },
    },
    {
      id: "project",
      accessorKey: "project",
      header: t("tokens.col.project"),
      cell: ({ row }) =>
        row.original.project ? (
          <span>
            {row.original.project}
            {row.original.scope.role ? <span className="text-muted-foreground"> · {row.original.scope.role}</span> : null}
          </span>
        ) : (
          <span className="text-muted-foreground">—</span>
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
      id: "lastUsed",
      accessorFn: (r) => r.lastUsed ?? 0,
      header: t("tokens.col.lastUsed"),
      cell: ({ row }) => fmt(row.original.lastUsed) || <span className="text-muted-foreground">{t("tokens.notUsed")}</span>,
    },
    {
      id: "actions",
      enableSorting: false,
      header: () => <span className="sr-only">{t("tokens.col.actions")}</span>,
      cell: ({ row }) => (
        <Button variant="outline" size="sm" aria-label={t("tokens.revokeOne", { id: row.original.id })} onClick={() => ask({ ids: [row.original.id] })}>
          {t("tokens.revoke")}
        </Button>
      ),
    },
  ];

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

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (rows.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("tokens.empty.title")}</EmptyTitle>
          <EmptyDescription>{admin ? t("tokens.empty.description") : t("tokens.empty.own")}</EmptyDescription>
        </EmptyHeader>
        {admin ? (
          <EmptyContent>
            <Button onClick={() => setGenerating(true)}>
              <Plus aria-hidden="true" />
              {t("tokens.generate")}
            </Button>
          </EmptyContent>
        ) : null}
      </Empty>
    );
  } else if (shown.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("tokens.noMatch.title")}</EmptyTitle>
          <EmptyDescription>{t("tokens.noMatch.description", { q: q.trim() })}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button variant="outline" size="sm" onClick={() => setQ("")}>
            {t("tokens.search.clear")}
          </Button>
        </EmptyContent>
      </Empty>
    );
  } else {
    body = (
      <section aria-label={t("tokens.list")}>
        <DataTable columns={columns} data={shown} getRowId={(r) => r.id} maxHeight="70vh" emptyLabel={t("tokens.noMatch.title")} />
      </section>
    );
  }

  const many = pending && "ids" in pending && pending.ids.length > 1 ? pending.ids : undefined;

  return (
    <section className="flex flex-col gap-4">
      <PageHeading
        title={t("tokens.title")}
        description={admin ? t("tokens.description") : t("tokens.description.own")}
        actions={
          admin ? (
            <span className="flex flex-wrap gap-2">
              {canManageRobots ? (
                <Button type="button" variant="outline" onClick={() => setRobotsOpen(true)}>
                  <Bot aria-hidden="true" />
                  {t("robots.title")}
                </Button>
              ) : null}
              <Button type="button" variant="outline" onClick={() => ask({ byValue: true })}>
                <KeyRound aria-hidden="true" />
                {t("tokens.revokeByValue")}
              </Button>
              <Button type="button" onClick={() => setGenerating(true)}>
                <Plus aria-hidden="true" />
                {t("tokens.generate")}
              </Button>
            </span>
          ) : undefined
        }
      />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      <div className="flex flex-wrap items-center gap-3">
        <SearchField
          id="tokens-q"
          label={t("tokens.search")}
          placeholder={t("tokens.search.placeholder")}
          value={q}
          onChange={(e) => setQ(e.target.value)}
          className="min-w-64 flex-1"
        />
        {admin && selected.size > 0 ? (
          <Button variant="destructive" size="sm" onClick={() => ask({ ids: [...selected].sort() })}>
            <Trash2 aria-hidden="true" />
            {t("tokens.revokeSelected", { count: selected.size })}
          </Button>
        ) : null}
        {list.isSuccess ? (
          <span className="text-xs text-muted-foreground" aria-live="polite">
            {q.trim() ? t("tokens.count.filtered", { shown: shown.length, total: rows.length }) : t("tokens.count", { total: rows.length })}
          </span>
        ) : null}
      </div>
      {body}
      {canManageRobots && robotsOpen ? <HarborRobotsDialog onClose={() => setRobotsOpen(false)} /> : null}
      {generating ? <GenerateTokenDialog onClose={() => setGenerating(false)} onCreated={setStatus} /> : null}
      {pending ? (
        <AlertDialog open onOpenChange={(o) => (o ? null : setPending(undefined))}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>
                {"byValue" in pending
                  ? t("tokens.revokeByValue.title")
                  : pending.ids.length === 1
                    ? t("tokens.revoke.title", { id: pending.ids[0] })
                    : t("tokens.revoke.titleMany", { count: pending.ids.length })}
              </AlertDialogTitle>
              <AlertDialogDescription>{"byValue" in pending ? t("tokens.revokeByValue.hint") : t("tokens.revoke.hint")}</AlertDialogDescription>
            </AlertDialogHeader>
            {"byValue" in pending ? (
              <Field>
                <FieldLabel htmlFor="token-revoke-value">{t("tokens.revokeByValue.field")}</FieldLabel>
                <Textarea
                  id="token-revoke-value"
                  rows={3}
                  className="font-mono text-xs"
                  value={tokenValue}
                  autoComplete="off"
                  spellCheck={false}
                  onChange={(e) => setTokenValue(e.target.value)}
                />
              </Field>
            ) : null}
            {many ? (
              <ul aria-label={t("tokens.revoke.list")} className="max-h-48 list-disc overflow-auto pl-6 font-mono text-sm">
                {many.map((id) => (
                  <li key={id}>{id}</li>
                ))}
              </ul>
            ) : null}
            {revoke.isError ? (
              <Alert variant="destructive" role="alert">
                <AlertDescription>{messageOf(revoke.error)}</AlertDescription>
              </Alert>
            ) : null}
            <AlertDialogFooter>
              <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
              <AlertDialogAction
                variant="destructive"
                disabled={revoke.isPending || ("byValue" in pending && !tokenValue.trim())}
                onClick={(e) => {
                  // Stay open until the server answered, so an error can be shown.
                  e.preventDefault();
                  revoke.mutate(pending);
                }}
              >
                {t("tokens.revoke")}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      ) : null}
    </section>
  );
}
