/**
 * `/admin/settings/proxies` (task 9.3): the outbound proxies of the system
 * configuration, referenced by key from remote repositories and webhooks.
 * Table with address, credentials, redirect hosts, the system default and the
 * repositories using each proxy; a dialog creates or edits one; removal is
 * blocked while a repository uses the proxy.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Pencil, Plus, Trash2 } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { DataTable, FilterBar } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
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
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { queries, type ProxyConfig } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { SwitchField, TextField } from "../repositories/fields";
import { NAME_PROBLEM_KEYS } from "./configModel";
import {
  PROXY_PROBLEM_KEYS,
  proxyDraft,
  proxyInvalid,
  proxyPatch,
  proxyProblems,
  proxyUsers,
  readProxies,
  removeProxyPatch,
  type ProxyDraft,
  type ProxyProblems,
} from "./proxiesModel";
import { message, StatusLine } from "./shared";
import { UnreadableConfig, useConfigPatch } from "./useConfig";

type Editing = { stored?: ProxyConfig };

function useProxies() {
  const { t } = useI18n();
  return useQuery({
    ...queries.systemConfiguration(),
    // The page edits these values: always read the current ones when it opens.
    staleTime: 0,
    select: (xml: string): ProxyConfig[] => {
      const p = readProxies(xml);
      if (!p) throw new UnreadableConfig(t("settings.unreadable"));
      return p;
    },
  });
}

/** Repository keys using a proxy, linked to their editor. */
function UsedBy({ users }: { users: { key: string; rclass: string }[] }) {
  const { t } = useI18n();
  if (users.length === 0) return <span className="text-muted-foreground">{t("proxies.unused")}</span>;
  return (
    <ul className="flex flex-wrap gap-1">
      {users.map((u) => (
        <li key={u.key}>
          <Link className="text-sm underline-offset-4 hover:underline" to={`/admin/repositories/${u.rclass}/${encodeURIComponent(u.key)}/edit`}>
            {u.key}
          </Link>
        </li>
      ))}
    </ul>
  );
}

export function ProxiesPage() {
  const { t } = useI18n();
  const config = useProxies();
  const repos = useQuery(queries.repositoryConfigurations());
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const [editing, setEditing] = useState<Editing>();
  const [removing, setRemoving] = useState<string>();
  const [done, setDone] = useState("");
  const remove = useConfigPatch((key: string) => removeProxyPatch(key), (key) => {
    setDone(t("proxies.removed", { key }));
    setRemoving(undefined);
  });

  const proxies = useMemo(() => config.data ?? [], [config.data]);
  const shown = proxies
    .filter((p) => !q || [p.key, p.host, ...p.redirectedToHosts].some((s) => s.toLowerCase().includes(q.toLowerCase())))
    .sort((a, b) => a.key.localeCompare(b.key));

  const { reset: resetRemove } = remove;
  const reposData = repos.data;
  const reposLoaded = repos.isSuccess;
  const columns = useMemo<ColumnDef<ProxyConfig, unknown>[]>(
    () => [
      {
        id: "key",
        accessorKey: "key",
        header: t("proxies.col.key"),
        cell: ({ row }) => (
          <span className="flex items-center gap-2">
            <span className="font-medium">{row.original.key}</span>
            {row.original.defaultProxy ? <StatusBadge variant="info">{t("proxies.default")}</StatusBadge> : null}
          </span>
        ),
      },
      {
        id: "address",
        accessorFn: (p) => `${p.host}:${p.port}`,
        header: t("proxies.col.address"),
        cell: ({ row }) => <code className="text-sm">{`${row.original.host}:${row.original.port}`}</code>,
      },
      {
        id: "credentials",
        accessorFn: (p) => p.username,
        header: t("proxies.col.credentials"),
        cell: ({ row }) => {
          const p = row.original;
          const parts = [p.username, p.domain || p.ntHost ? t("proxies.ntlm", { domain: p.domain || "–", host: p.ntHost || "–" }) : ""].filter(Boolean);
          return parts.length ? <span className="text-sm">{parts.join(" · ")}</span> : <span className="text-muted-foreground">{t("proxies.noCredentials")}</span>;
        },
      },
      {
        id: "redirect",
        accessorFn: (p) => p.redirectedToHosts.length,
        header: t("proxies.col.redirect"),
        enableSorting: false,
        cell: ({ row }) =>
          row.original.redirectedToHosts.length === 0 ? (
            <span className="text-muted-foreground">{t("proxies.none")}</span>
          ) : (
            <ul className="flex flex-wrap gap-1" aria-label={t("proxies.redirect.of", { key: row.original.key })}>
              {row.original.redirectedToHosts.map((h) => (
                <li key={h}>
                  <Badge variant="outline">{h}</Badge>
                </li>
              ))}
            </ul>
          ),
      },
      {
        id: "usedBy",
        header: t("proxies.col.usedBy"),
        enableSorting: false,
        cell: ({ row }) => (reposLoaded ? <UsedBy users={proxyUsers(reposData, row.original.key)} /> : <span className="text-muted-foreground">–</span>),
      },
      {
        id: "actions",
        header: t("proxies.col.actions"),
        enableSorting: false,
        meta: { align: "right" },
        cell: ({ row }) => (
          <div className="flex justify-end gap-1">
            <Button type="button" variant="ghost" size="sm" aria-label={t("proxies.edit.label", { key: row.original.key })} onClick={() => setEditing({ stored: row.original })}>
              <Pencil aria-hidden="true" />
              {t("proxies.edit")}
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              aria-label={t("proxies.remove.label", { key: row.original.key })}
              onClick={() => {
                resetRemove();
                setRemoving(row.original.key);
              }}
            >
              <Trash2 aria-hidden="true" />
              {t("proxies.remove")}
            </Button>
          </div>
        ),
      },
    ],
    [t, resetRemove, reposData, reposLoaded, setEditing, setRemoving],
  );

  const newButton = (
    <Button type="button" onClick={() => setEditing({})}>
      <Plus aria-hidden="true" />
      {t("proxies.new")}
    </Button>
  );

  let body;
  if (config.isPending) body = <Loading />;
  else if (config.isError) body = <ErrorState error={config.error} onRetry={() => void config.refetch()} />;
  else if (proxies.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("proxies.empty")}</EmptyTitle>
          <EmptyDescription>{t("proxies.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{newButton}</EmptyContent>
      </Empty>
    );
  else
    body = (
      <>
        {repos.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>
              <span>{t("proxies.usage.failed", { error: message(repos.error) })}</span>
              <Button type="button" variant="outline" size="sm" className="mt-2" onClick={() => void repos.refetch()}>
                {t("common.retry")}
              </Button>
            </AlertDescription>
          </Alert>
        ) : null}
        <FilterBar
          searchValue={q}
          onSearchChange={(s) =>
            setParams(
              (prev) => {
                const p = new URLSearchParams(prev);
                if (s) p.set("q", s);
                else p.delete("q");
                return p;
              },
              { replace: true },
            )
          }
          searchPlaceholder={t("proxies.filter")}
          viewToggle={
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {t("settings.count", { shown: shown.length, total: proxies.length })}
            </span>
          }
        />
        <DataTable columns={columns} data={shown} getRowId={(p) => p.key} emptyLabel={t("settings.noMatch")} />
      </>
    );

  const removingUsers = removing && repos.isSuccess ? proxyUsers(repos.data, removing) : [];
  const blocked = removingUsers.length > 0;

  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("proxies.title")} description={t("proxies.description")} actions={config.isSuccess ? newButton : null} />
      <StatusLine text={done} />
      {body}
      {editing ? (
        <ProxyDialog
          stored={editing.stored}
          all={proxies}
          onSaved={(key) => {
            setDone(t(editing.stored ? "proxies.saved" : "proxies.created", { key }));
            setEditing(undefined);
          }}
          onClose={() => setEditing(undefined)}
        />
      ) : null}
      <AlertDialog open={removing !== undefined} onOpenChange={(o) => !o && setRemoving(undefined)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("proxies.remove.title", { key: removing ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t(blocked ? "proxies.remove.blocked" : "proxies.remove.description")}</AlertDialogDescription>
          </AlertDialogHeader>
          {repos.isPending ? <Loading /> : null}
          {repos.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>
                <span>{t("proxies.usage.unknown")}</span>
                <Button type="button" variant="outline" size="sm" className="mt-2" onClick={() => void repos.refetch()}>
                  {t("common.retry")}
                </Button>
              </AlertDescription>
            </Alert>
          ) : null}
          {blocked ? (
            <div className="text-sm">
              <p className="mb-1 font-medium">{t("proxies.remove.usedBy")}</p>
              <UsedBy users={removingUsers} />
            </div>
          ) : null}
          {remove.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(remove.error)}</AlertDescription>
            </Alert>
          ) : null}
          <AlertDialogFooter>
            <AlertDialogCancel>{t(blocked ? "common.close" : "common.cancel")}</AlertDialogCancel>
            {blocked ? null : (
              <AlertDialogAction
                variant="destructive"
                // Removal waits for the usage check: a proxy in use must not go.
                disabled={remove.isPending || !repos.isSuccess}
                onClick={(e) => {
                  e.preventDefault();
                  if (removing && !remove.isPending && repos.isSuccess) remove.mutate(removing);
                }}
              >
                {t("proxies.remove")}
              </AlertDialogAction>
            )}
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

function ProxyDialog({ stored, all, onSaved, onClose }: { stored?: ProxyConfig; all: ProxyConfig[]; onSaved: (key: string) => void; onClose: () => void }) {
  const { t } = useI18n();
  const id = useId();
  const [draft, setDraft] = useState<ProxyDraft>(() => proxyDraft(stored));
  const [tried, setTried] = useState(false);
  const set = (patch: Partial<ProxyDraft>) => setDraft((d) => ({ ...d, ...patch }));
  const others = all.map((p) => p.key).filter((k) => k !== stored?.key);
  const problems = proxyProblems(draft, others);
  const otherDefault = all.find((p) => p.defaultProxy && p.key !== stored?.key);
  const save = useConfigPatch((d: ProxyDraft) => proxyPatch(d, all), (d) => onSaved(d.key.trim()));

  const err = (f: keyof ProxyProblems): string | undefined => {
    const p = problems[f];
    if (!p) return undefined;
    // Required fields complain once Save was tried; wrong values as soon as they are typed.
    if (p === "required" && !tried) return undefined;
    if (f === "key") return t(NAME_PROBLEM_KEYS[p as keyof typeof NAME_PROBLEM_KEYS]);
    return t(PROXY_PROBLEM_KEYS[f][p]);
  };

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-xl">
        <form
          noValidate
          aria-label={t("proxies.form")}
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            setTried(true);
            if (!proxyInvalid(problems) && !save.isPending) save.mutate(draft);
          }}
        >
          <DialogHeader>
            <DialogTitle>{stored ? t("proxies.dialog.edit", { key: stored.key }) : t("proxies.dialog.new")}</DialogTitle>
            <DialogDescription>{t("proxies.dialog.description")}</DialogDescription>
          </DialogHeader>
          <TextField
            id={`${id}-key`}
            label={t("proxies.field.key")}
            value={draft.key}
            onChange={(key) => set({ key })}
            readOnly={Boolean(stored)}
            hint={t(stored ? "proxies.field.key.locked" : "settings.name.hint")}
            error={stored ? undefined : err("key")}
            autoComplete="off"
          />
          <div className="grid gap-4 sm:grid-cols-[1fr_8rem]">
            <TextField id={`${id}-host`} label={t("proxies.field.host")} value={draft.host} onChange={(host) => set({ host })} hint={t("proxies.field.host.hint")} error={err("host")} autoComplete="off" />
            <TextField id={`${id}-port`} label={t("proxies.field.port")} value={draft.port} onChange={(port) => set({ port })} error={err("port")} inputMode="numeric" autoComplete="off" />
          </div>
          <fieldset className="flex flex-col gap-4">
            <legend className="mb-1 text-sm font-medium">{t("proxies.section.auth")}</legend>
            <TextField id={`${id}-user`} label={t("proxies.field.username")} value={draft.username} onChange={(username) => set({ username })} autoComplete="off" hint={stored?.username ? t("proxies.field.username.hint") : undefined} />
            <TextField
              id={`${id}-password`}
              type="password"
              label={t("proxies.field.password")}
              value={draft.password}
              onChange={(password) => set({ password })}
              autoComplete="new-password"
              hint={t(stored?.hasPassword ? "proxies.field.password.keep" : "proxies.field.password.hint")}
              error={err("password")}
            />
            <div className="grid gap-4 sm:grid-cols-2">
              <TextField id={`${id}-nthost`} label={t("proxies.field.ntHost")} value={draft.ntHost} onChange={(ntHost) => set({ ntHost })} autoComplete="off" />
              <TextField id={`${id}-domain`} label={t("proxies.field.domain")} value={draft.domain} onChange={(domain) => set({ domain })} autoComplete="off" />
            </div>
          </fieldset>
          <TextField
            id={`${id}-redirect`}
            multiline
            label={t("proxies.field.redirect")}
            value={draft.redirectedToHosts}
            onChange={(redirectedToHosts) => set({ redirectedToHosts })}
            hint={t("proxies.field.redirect.hint")}
            error={err("redirectedToHosts")}
          />
          <SwitchField
            id={`${id}-default`}
            label={t("proxies.field.default")}
            hint={draft.defaultProxy && otherDefault ? t("proxies.field.default.replaces", { key: otherDefault.key }) : t("proxies.field.default.hint")}
            checked={draft.defaultProxy}
            onChange={(defaultProxy) => set({ defaultProxy })}
          />
          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(save.error)}</AlertDescription>
            </Alert>
          ) : null}
          {tried && proxyInvalid(problems) ? (
            <p role="alert" className="text-sm text-destructive">
              {t("settings.fixErrors")}
            </p>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("settings.saving") : t(stored ? "settings.save" : "proxies.create")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
