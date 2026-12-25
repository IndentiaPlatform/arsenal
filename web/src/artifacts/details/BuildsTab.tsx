import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Link } from "react-router";
import { DataTable } from "@indentia/ui/ops/data";
import { queries } from "../../api";
import { withScope } from "../../app/scope";
import { ErrorState, Loading } from "../../components/State";
import { useI18n } from "../../i18n/i18n";

type Row = { name: string; lastStarted?: string };

/**
 * Builds tab of a file: the builds (of the header project) whose latest run
 * deployed it. Consumers are not listed: no public call finds them yet.
 */
export function BuildsTab({ repo, path, project }: { repo: string; path: string; project?: string }) {
  const { t } = useI18n();
  const builds = useQuery(queries.itemBuilds(project, repo, path));

  const columns: ColumnDef<Row, unknown>[] = [
    {
      accessorKey: "name",
      header: t("artifacts.builds.name"),
      cell: ({ row }) => (
        <Link className="text-primary hover:underline" to={withScope(`/builds/${encodeURIComponent(row.original.name)}`, project)}>
          {row.original.name}
        </Link>
      ),
    },
    {
      accessorKey: "lastStarted",
      header: t("artifacts.builds.started"),
      cell: ({ row }) => (row.original.lastStarted ? new Date(row.original.lastStarted).toLocaleString() : "—"),
    },
  ];

  return (
    <section aria-label={t("artifacts.tab.builds")} className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("artifacts.builds.hint", { limit: queries.ITEM_BUILDS_LIMIT })}</p>
      {builds.isPending ? (
        <Loading />
      ) : builds.isError ? (
        <ErrorState error={builds.error} onRetry={() => builds.refetch()} />
      ) : (
        <DataTable columns={columns} data={builds.data} getRowId={(r) => r.name} emptyLabel={t("artifacts.builds.empty")} />
      )}
    </section>
  );
}
