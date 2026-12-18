/**
 * `/admin/roles` (task 5.6): every global role with its type, environments
 * and the actions it grants per resource. Tabs split all, predefined and
 * custom roles; an environment filter and a partial name, description or
 * action search narrow the list (search in `?q=`). New role and Edit open a
 * drawer (`RoleSheet`); predefined roles open read-only and cannot be deleted.
 */
import { useQuery } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import { DataTable } from "@indentia/ui/ops/data";
import { PageHeading, SearchField } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { queries } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { buildRoleRow, environmentsOf, matchesRole, type RoleKind } from "./model";
import { DeleteRoleDialog, useRoleColumns } from "./RoleTable";
import { RoleSheet } from "./RoleSheet";

type Tab = "all" | RoleKind;
const TABS: Tab[] = ["all", "predefined", "custom"];

export function RolesPage() {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const q = params.get("q") ?? "";
  const [tab, setTab] = useState<Tab>("all");
  const [environment, setEnvironment] = useState("");
  const list = useQuery(queries.roleList());
  const rows = useMemo(() => (list.data ?? []).map(buildRoleRow), [list.data]);
  const environments = environmentsOf(rows);
  const countOf = (kind: Tab) => rows.filter((r) => kind === "all" || r.kind === kind).length;
  const shown = rows.filter((r) => matchesRole(r, { kind: tab, environment, query: q }));
  const filtered = Boolean(q.trim() || environment);

  const [editing, setEditing] = useState<{ name?: string }>();
  const [deleting, setDeleting] = useState<string>();
  const [status, setStatus] = useState("");

  const askDelete = (name: string) => setDeleting(name);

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
  const clearFilters = () => {
    setQ("");
    setEnvironment("");
  };

  const columns = useRoleColumns({ open: (name) => setEditing({ name }), remove: askDelete, editable: (r) => r.kind === "custom" });

  const newButton = (
    <Button type="button" onClick={() => setEditing({})}>
      <Plus aria-hidden="true" />
      {t("roles.new")}
    </Button>
  );

  let body;
  if (list.isPending) body = <Loading />;
  else if (list.isError) body = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (rows.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("roles.empty.title")}</EmptyTitle>
          <EmptyDescription>{t("roles.empty.description")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{newButton}</EmptyContent>
      </Empty>
    );
  } else {
    body = (
      <Tabs value={tab} onValueChange={(v) => setTab(v as Tab)}>
        <TabsList variant="line" aria-label={t("roles.tabs")}>
          {TABS.map((k) => (
            <TabsTrigger key={k} value={k}>
              {t(`roles.tab.${k}` as MessageKey)}
              <Badge variant="secondary" className="ml-1 tabular-nums">
                {countOf(k)}
              </Badge>
            </TabsTrigger>
          ))}
        </TabsList>
        {TABS.map((k) => (
          <TabsContent key={k} value={k} className="pt-4">
            {shown.length === 0 ? (
              <Empty className="border">
                <EmptyHeader>
                  <EmptyTitle>{t("roles.noMatch.title")}</EmptyTitle>
                  <EmptyDescription>{filtered ? t("roles.noMatch.description") : t("roles.noMatch.tab")}</EmptyDescription>
                </EmptyHeader>
                <EmptyContent>
                  {filtered ? (
                    <Button variant="outline" size="sm" onClick={clearFilters}>
                      {t("roles.filters.clear")}
                    </Button>
                  ) : k === "custom" ? (
                    newButton
                  ) : null}
                </EmptyContent>
              </Empty>
            ) : (
              <section aria-label={t("roles.list")}>
                <DataTable columns={columns} data={shown} getRowId={(r) => r.name} maxHeight="70vh" emptyLabel={t("roles.noMatch.title")} />
              </section>
            )}
          </TabsContent>
        ))}
      </Tabs>
    );
  }

  return (
    <section className="flex flex-col gap-4">
      <PageHeading title={t("roles.title")} description={t("roles.description")} actions={newButton} />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      <div className="flex flex-wrap items-end gap-3">
        <SearchField
          id="roles-q"
          label={t("roles.search")}
          placeholder={t("roles.search.placeholder")}
          value={q}
          onChange={(e) => setQ(e.target.value)}
          className="min-w-64 flex-1"
        />
        <div className="flex flex-col gap-1">
          <Label htmlFor="roles-environment">{t("roles.filter.environment")}</Label>
          <NativeSelect id="roles-environment" value={environment} onChange={(e) => setEnvironment(e.target.value)}>
            <NativeSelectOption value="">{t("roles.filter.environment.all")}</NativeSelectOption>
            {environments.map((e) => (
              <NativeSelectOption key={e} value={e}>
                {e}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </div>
        {list.isSuccess ? (
          <span className="text-xs text-muted-foreground" aria-live="polite">
            {filtered || tab !== "all" ? t("roles.count.filtered", { shown: shown.length, total: rows.length }) : t("roles.count", { total: rows.length })}
          </span>
        ) : null}
      </div>
      {body}
      {editing ? (
        <RoleSheet name={editing.name} existing={rows.map((r) => r.name)} onClose={() => setEditing(undefined)} onSaved={setStatus} />
      ) : null}
      {deleting ? (
        <DeleteRoleDialog
          name={deleting}
          onClose={() => setDeleting(undefined)}
          onDeleted={(name) => {
            setStatus(t("roles.deleted", { name }));
            setDeleting(undefined);
          }}
        />
      ) : null}
    </section>
  );
}
