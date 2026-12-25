/**
 * Shared parts of the role lists: the columns (name, type, environments,
 * actions per resource, description, row menu) of `/admin/roles` (task 5.6)
 * and of a project's roles (task 6.2), and the confirmed delete.
 */
import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Eye, MoreHorizontal, Pencil, Trash2 } from "lucide-react";
import { useMemo } from "react";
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
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { messageOf } from "../users/UserSheet";
import type { RoleRow } from "./model";
import { RESOURCE_KEYS, VERB_KEYS } from "./labels";
import { globalRoleSource, type RoleSource } from "./source";

const dash = <span className="text-muted-foreground">—</span>;

export function useRoleColumns({
  open,
  remove,
  editable,
  typeLabel,
}: {
  /** Opens the drawer of a role (edit or read-only view). */
  open: (name: string) => void;
  remove: (name: string) => void;
  /** Whether a row can be changed and deleted. */
  editable: (row: RoleRow) => boolean;
  /** Type badge of a row; predefined/custom when absent. */
  typeLabel?: (row: RoleRow) => { key: MessageKey; strong: boolean };
}): ColumnDef<RoleRow, unknown>[] {
  const { t } = useI18n();
  return useMemo<ColumnDef<RoleRow, unknown>[]>(
    () => [
      {
        id: "name",
        accessorKey: "name",
        header: t("roles.col.name"),
        cell: ({ row }) => (
          <Button variant="link" className="h-auto p-0 font-medium" onClick={() => open(row.original.name)}>
            {row.original.name}
          </Button>
        ),
      },
      {
        id: "type",
        accessorFn: (r) => (typeLabel ? typeLabel(r).key : r.kind),
        header: t("roles.col.type"),
        cell: ({ row }) => {
          const label = typeLabel?.(row.original) ?? {
            key: row.original.kind === "custom" ? ("roles.kind.custom" as const) : ("roles.kind.predefined" as const),
            strong: row.original.kind === "custom",
          };
          return <Badge variant={label.strong ? "default" : "secondary"}>{t(label.key)}</Badge>;
        },
      },
      {
        id: "environments",
        accessorFn: (r) => r.environments.join(","),
        header: t("roles.col.environments"),
        cell: ({ row }) =>
          row.original.environments.length ? (
            <span className="flex flex-wrap gap-1">
              {row.original.environments.map((e) => (
                <Badge key={e} variant="outline">
                  {e}
                </Badge>
              ))}
            </span>
          ) : (
            dash
          ),
      },
      {
        id: "actions",
        accessorFn: (r) => r.actionCount,
        header: t("roles.col.actions"),
        cell: ({ row }) =>
          row.original.actionCount === 0 ? (
            dash
          ) : (
            <ul className="flex flex-col gap-1 whitespace-normal">
              {row.original.grants.map((g) => (
                <li key={g.resource} className="flex flex-wrap items-center gap-1">
                  <span className="text-xs text-muted-foreground">{t(RESOURCE_KEYS[g.resource])}:</span>
                  {g.verbs.map((v) => (
                    <Badge key={v} variant="outline">
                      {t(VERB_KEYS[v])}
                    </Badge>
                  ))}
                </li>
              ))}
              {row.original.other.length ? (
                <li className="flex flex-wrap items-center gap-1">
                  <span className="text-xs text-muted-foreground">{t("roles.resource.other")}:</span>
                  {row.original.other.map((a) => (
                    <Badge key={a} variant="outline" className="font-mono">
                      {a}
                    </Badge>
                  ))}
                </li>
              ) : null}
            </ul>
          ),
      },
      {
        id: "description",
        accessorKey: "description",
        header: t("roles.col.description"),
        cell: ({ row }) => <span className="whitespace-normal">{row.original.description || dash}</span>,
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
              {editable(row.original) ? (
                <>
                  <DropdownMenuItem onSelect={() => open(row.original.name)}>
                    <Pencil aria-hidden="true" />
                    {t("users.action.edit")}
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem variant="destructive" onSelect={() => remove(row.original.name)}>
                    <Trash2 aria-hidden="true" />
                    {t("users.action.delete")}
                  </DropdownMenuItem>
                </>
              ) : (
                <DropdownMenuItem onSelect={() => open(row.original.name)}>
                  <Eye aria-hidden="true" />
                  {t("roles.action.view")}
                </DropdownMenuItem>
              )}
            </DropdownMenuContent>
          </DropdownMenu>
        ),
      },
    ],
    // The callers pass stable functions (state setters and module-level helpers).
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t],
  );
}

/** Confirmed delete of one role; stays open on a refusal so it can be shown. */
export function DeleteRoleDialog({
  name,
  onClose,
  onDeleted,
  source = globalRoleSource,
}: {
  name: string;
  onClose: () => void;
  onDeleted: (name: string) => void;
  source?: RoleSource;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const remove = useMutation({
    mutationFn: () => source.remove(name),
    onSuccess: () => {
      client.removeQueries({ queryKey: source.detailKey(name) });
      onDeleted(name);
    },
    onSettled: () => client.invalidateQueries({ queryKey: source.invalidate }),
  });
  return (
    <AlertDialog open onOpenChange={(o) => (o ? null : onClose())}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("roles.delete.title", { name })}</AlertDialogTitle>
          <AlertDialogDescription>{t("roles.delete.hint")}</AlertDialogDescription>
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
              e.preventDefault();
              remove.mutate();
            }}
          >
            {t("users.action.delete")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
