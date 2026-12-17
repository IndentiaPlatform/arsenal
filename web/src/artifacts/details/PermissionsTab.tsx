import { useId, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { DataTable } from "@indentia/ui/ops/data";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { Label } from "@indentia/ui/primitives/label";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { queries } from "../../api";
import { ErrorState, Loading } from "../../components/State";
import { useI18n } from "../../i18n/i18n";
import type { RepoClassName } from "../adapter";
import { grantsForItem, type EffectiveGrant } from "./model";

type Kind = "user" | "group";

/**
 * Effective Permissions tab (admins only: the permission API is admin-only).
 * Looks up the permission targets of one user or group and keeps those whose
 * repositories and include/exclude patterns cover this item. Starts with the
 * signed-in user.
 */
export function PermissionsTab({
  repo,
  path,
  currentUser,
}: {
  repo: { key: string; cls: RepoClassName };
  path: string;
  currentUser: string;
}) {
  const { t } = useI18n();
  const id = useId();
  const [draft, setDraft] = useState<{ kind: Kind; name: string }>({ kind: "user", name: currentUser });
  const [principal, setPrincipal] = useState(draft);
  const targets = useQuery(queries.permissions(principal.kind, principal.name));

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (draft.name.trim()) setPrincipal({ kind: draft.kind, name: draft.name.trim() });
  };

  const columns: ColumnDef<EffectiveGrant, unknown>[] = [
    { accessorKey: "target", header: t("artifacts.perm.target") },
    {
      id: "actions",
      header: t("artifacts.perm.actions"),
      enableSorting: false,
      cell: ({ row }) => (
        <span className="flex flex-wrap gap-1">
          {row.original.actions.map((a) => (
            <Badge key={a} variant="outline" className="font-mono">
              {a}
            </Badge>
          ))}
        </span>
      ),
    },
  ];

  let body;
  if (targets.isPending) body = <Loading />;
  else if (targets.isError) body = <ErrorState error={targets.error} onRetry={() => targets.refetch()} />;
  else {
    const grants = grantsForItem(targets.data, repo, path);
    body = (
      <DataTable
        columns={columns}
        data={grants}
        getRowId={(g) => g.target}
        emptyLabel={t("artifacts.perm.empty", { name: principal.name })}
      />
    );
  }

  return (
    <section aria-label={t("artifacts.tab.permissions")} className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("artifacts.perm.hint")}</p>
      <form onSubmit={submit} className="flex flex-wrap items-end gap-2">
        <div className="flex flex-col gap-1">
          <Label htmlFor={`${id}-kind`}>{t("artifacts.perm.kind")}</Label>
          <NativeSelect
            id={`${id}-kind`}
            size="sm"
            value={draft.kind}
            onChange={(e) => setDraft((d) => ({ ...d, kind: e.target.value as Kind }))}
          >
            <NativeSelectOption value="user">{t("artifacts.perm.user")}</NativeSelectOption>
            <NativeSelectOption value="group">{t("artifacts.perm.group")}</NativeSelectOption>
          </NativeSelect>
        </div>
        <div className="flex min-w-32 flex-1 flex-col gap-1">
          <Label htmlFor={`${id}-name`}>{t("artifacts.perm.name")}</Label>
          <Input
            id={`${id}-name`}
            className="h-8"
            value={draft.name}
            required
            onChange={(e) => setDraft((d) => ({ ...d, name: e.target.value }))}
          />
        </div>
        <Button type="submit" size="sm">
          {t("artifacts.perm.check")}
        </Button>
      </form>
      <h3 className="text-xs font-semibold" aria-live="polite">
        {t(principal.kind === "user" ? "artifacts.perm.ofUser" : "artifacts.perm.ofGroup", { name: principal.name })}
      </h3>
      {body}
    </section>
  );
}
