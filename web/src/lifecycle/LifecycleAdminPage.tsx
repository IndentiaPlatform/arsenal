/**
 * `/admin/lifecycle` (task 8.6): the stages of the scope on top and its
 * lifecycle below, scoped by the header project selector (`?project=`).
 * With All projects: global stages (create, edit repositories, delete) and
 * the global lifecycle. With one project: the project's own stages are
 * editable, global ones read-only, and the project's lifecycle is edited.
 * The release stage (PROD) is reserved: never edited, deleted or moved.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Pencil, Plus, Trash2 } from "lucide-react";
import { useMemo, useState } from "react";
import { DataTable, TagChip } from "@indentia/ui/ops/data";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { useProjectScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { lifecycleOf } from "../releases/queries";
import { LifecycleEditor } from "./LifecycleEditor";
import { promoteStages, releaseStageOf, stageRows, type StageRow } from "./model";
import { stageList } from "./queries";
import { CreateStageDialog, DeleteStageDialog, EditStageDialog } from "./StageDialogs";

export function LifecycleAdminPage() {
  const { t } = useI18n();
  const [project] = useProjectScope();
  const list = useQuery(stageList(project));
  const lifecycle = useQuery(lifecycleOf(project));
  const order = useMemo(() => promoteStages(lifecycle.data), [lifecycle.data]);
  const release = releaseStageOf(lifecycle.data);
  const rows = useMemo(() => stageRows(list.data ?? [], [...order, release]), [list.data, order, release]);
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<string>();
  const [deleting, setDeleting] = useState<StageRow>();
  const [status, setStatus] = useState("");

  const editable = (r: StageRow) => !r.reserved && (project ? r.scope === "project" && r.project === project : r.scope === "global");

  const columns: ColumnDef<StageRow, unknown>[] = [
    {
      id: "name",
      accessorKey: "name",
      header: t("lifecycle.col.name"),
      cell: ({ row }) => (
        <span className="flex items-center gap-2 font-medium">
          {row.original.name}
          {row.original.reserved ? <Badge variant="outline">{t("lifecycle.releaseStage")}</Badge> : null}
        </span>
      ),
    },
    {
      id: "scope",
      accessorKey: "scope",
      header: t("lifecycle.col.scope"),
      cell: ({ row }) => (
        <Badge variant={row.original.scope === "project" ? "default" : "secondary"}>{t(`lifecycle.scope.${row.original.scope}` as MessageKey)}</Badge>
      ),
    },
    { id: "category", accessorKey: "category", header: t("lifecycle.col.category"), cell: ({ row }) => t(`lifecycle.category.${row.original.category}` as MessageKey) },
    {
      id: "environment",
      accessorKey: "environment",
      header: t("lifecycle.col.environment"),
      cell: ({ row }) => row.original.environment ?? <span className="text-muted-foreground">{t("lifecycle.none")}</span>,
    },
    {
      id: "repositories",
      enableSorting: false,
      header: t("lifecycle.col.repositories"),
      cell: ({ row }) =>
        row.original.repositories.length ? (
          <span className="flex flex-wrap gap-1">
            {row.original.repositories.map((r) => (
              <TagChip key={r} label={r} />
            ))}
          </span>
        ) : (
          <span className="text-muted-foreground">{t("lifecycle.none")}</span>
        ),
    },
    {
      id: "attached",
      accessorKey: "attached",
      header: t("lifecycle.col.attached"),
      cell: ({ row }) =>
        row.original.attached ? <Badge variant="secondary">{t("lifecycle.attached")}</Badge> : <span className="text-muted-foreground">{t("lifecycle.notAttached")}</span>,
    },
    {
      id: "actions",
      enableSorting: false,
      header: () => <span className="sr-only">{t("users.col.actions")}</span>,
      cell: ({ row }) => {
        const r = row.original;
        if (!editable(r)) {
          return <span className="text-xs text-muted-foreground">{t(r.reserved ? "lifecycle.reserved" : "lifecycle.readOnly")}</span>;
        }
        return (
          <div className="flex justify-end gap-1">
            <Button type="button" variant="ghost" size="icon" aria-label={t("lifecycle.stage.edit", { name: r.name })} onClick={() => setEditing(r.name)}>
              <Pencil aria-hidden="true" />
            </Button>
            <Button type="button" variant="ghost" size="icon" aria-label={t("lifecycle.stage.delete", { name: r.name })} onClick={() => setDeleting(r)}>
              <Trash2 aria-hidden="true" />
            </Button>
          </div>
        );
      },
    },
  ];

  const newButton = (
    <Button type="button" onClick={() => setCreating(true)} disabled={!list.isSuccess}>
      <Plus aria-hidden="true" />
      {t(project ? "lifecycle.stage.new.projectButton" : "lifecycle.stage.newButton")}
    </Button>
  );

  let stagesBody;
  if (list.isPending) stagesBody = <Loading />;
  else if (list.isError) stagesBody = <ErrorState error={list.error} onRetry={() => void list.refetch()} />;
  else if (rows.length === 0)
    stagesBody = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("lifecycle.stages.empty")}</EmptyTitle>
          <EmptyDescription>{t("lifecycle.stages.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{newButton}</EmptyContent>
      </Empty>
    );
  else stagesBody = <DataTable columns={columns} data={rows} getRowId={(r) => r.name} maxHeight="50vh" emptyLabel={t("lifecycle.stages.empty")} />;

  let lifecycleBody;
  if (lifecycle.isPending) lifecycleBody = <Loading />;
  else if (lifecycle.isError)
    lifecycleBody = (
      <section aria-label={t("lifecycle.lifecycle.label")}>
        <ErrorState error={lifecycle.error} onRetry={() => void lifecycle.refetch()} />
      </section>
    );
  else
    lifecycleBody = (
      // Remount after a save so the editor starts from the saved order.
      <LifecycleEditor key={`${project ?? ""}:${order.join(",")}`} project={project} order={order} release={release} rows={list.isSuccess ? rows : []} onSaved={setStatus} />
    );

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("lifecycle.title")}
        description={project ? t("lifecycle.description.project", { project }) : t("lifecycle.description.global")}
        actions={newButton}
      />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      <section aria-labelledby="lifecycle-stages-heading" className="flex flex-col gap-2">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <h2 id="lifecycle-stages-heading" className="text-lg font-semibold">
            {t("lifecycle.stages")}
          </h2>
          {list.isSuccess ? (
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {t("lifecycle.stages.count", { total: rows.length })}
            </span>
          ) : null}
        </div>
        <p className="text-sm text-muted-foreground">{project ? t("lifecycle.stages.hint.project", { project }) : t("lifecycle.stages.hint.global")}</p>
        {stagesBody}
      </section>
      {lifecycleBody}
      {creating ? (
        <CreateStageDialog project={project} existing={rows.map((r) => r.name)} onClose={() => setCreating(false)} onSaved={setStatus} />
      ) : null}
      {editing ? <EditStageDialog project={project} name={editing} onClose={() => setEditing(undefined)} onSaved={setStatus} /> : null}
      {deleting ? (
        <DeleteStageDialog
          project={project}
          name={deleting.name}
          attached={deleting.attached}
          onClose={() => setDeleting(undefined)}
          onDeleted={(message) => {
            setStatus(message);
            setDeleting(undefined);
          }}
        />
      ) : null}
    </section>
  );
}
