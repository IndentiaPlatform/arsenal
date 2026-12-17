/**
 * `/builds/:name` (task 7.1): the runs of a build with number, start time,
 * latest promotion status and CI server. Runs can be selected to create a
 * release bundle from them (task 8.2); admins can delete them, rename the
 * build and discard old runs. Page in `?page=`; header project scope kept.
 */
import { useQueries, useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { ArrowLeft, ExternalLink, MoreHorizontal, Package, Trash2 } from "lucide-react";
import { useMemo, useState, type ReactNode } from "react";
import { Link, useLocation, useNavigate, useParams, useSearchParams } from "react-router";
import { DataTable } from "@indentia/ui/ops/data";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@indentia/ui/primitives/dropdown-menu";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { ApiError, queries } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { PagePagination } from "../components/PagePagination";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { DeleteRunsDialog, RenameBuildDialog, RetentionDialog } from "./BuildDialogs";
import { None, PAGE_SIZE } from "./BuildsPage";
import { buildPath, ciServer, latestStatus, runRows, type RunRow } from "./model";
import { buildList, buildRun, buildRuns } from "./queries";

/** Where Create release bundle goes (task 8.2): the build and the chosen runs as its source. */
export const releaseBundleFromBuild = (name: string, numbers: string[], project?: string) =>
  withScope(`/release-bundles/new?${new URLSearchParams({ source: "builds", build: name, numbers: numbers.join(",") }).toString()}`, project);

type Dialog = { kind: "delete"; numbers: string[] } | { kind: "rename" } | { kind: "retention" };

/** The page of the build in the path; a new name (after a rename) starts a fresh page. */
export function BuildRoute() {
  const name = useParams().name ?? "";
  return <BuildPage key={name} name={name} />;
}

export function BuildPage({ name }: { name: string }) {
  const { t, locale } = useI18n();
  const [project] = useProjectScope();
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const location = useLocation();
  const me = useQuery(queries.me());
  const isAdmin = !!me.data?.is_admin;
  const runsQuery = useQuery(buildRuns(name, project));
  const runs = useMemo(() => runRows(runsQuery.data ?? []), [runsQuery.data]);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [dialog, setDialog] = useState<Dialog>();
  const [status, setStatus] = useState<string>(() => (location.state as { status?: string } | null)?.status ?? "");
  // Other build names of the project, so a rename cannot take one (only read once the dialog opens).
  const others = useQuery({ ...buildList(project, []), enabled: dialog?.kind === "rename" });

  const pages = Math.max(1, Math.ceil(runs.length / PAGE_SIZE));
  const page = Math.min(Math.max(1, Number(params.get("page") ?? 1) || 1), pages);
  const pageRows = runs.slice((page - 1) * PAGE_SIZE, page * PAGE_SIZE);
  const infos = useQueries({ queries: pageRows.map((r) => buildRun(name, r.number, project)) });
  const infoOf = new Map(pageRows.map((r, i) => [r.number, infos[i]]));
  const chosen = runs.filter((r) => selected.has(r.number)).map((r) => r.number);
  const pageSelected = pageRows.filter((r) => selected.has(r.number)).length;

  const toggle = (numbers: string[], on: boolean) =>
    setSelected((prev) => {
      const next = new Set(prev);
      for (const n of numbers) {
        if (on) next.add(n);
        else next.delete(n);
      }
      return next;
    });

  const infoCell = (row: RunRow, render: (info: NonNullable<(typeof infos)[number]["data"]>) => ReactNode) => {
    const q = infoOf.get(row.number);
    if (!q || q.isPending) return <span className="text-muted-foreground">{t("builds.runs.loading")}</span>;
    if (q.isError) return <span className="text-destructive" title={q.error.message}>{t("builds.info.error")}</span>;
    return render(q.data);
  };

  const columns: ColumnDef<RunRow, unknown>[] = [
    {
      id: "select",
      enableSorting: false,
      header: () => (
        <Checkbox
          aria-label={t("builds.selectPage")}
          checked={pageSelected === 0 ? false : pageSelected === pageRows.length ? true : "indeterminate"}
          onCheckedChange={(v) => toggle(pageRows.map((r) => r.number), v === true)}
        />
      ),
      cell: ({ row }) => (
        <Checkbox
          aria-label={t("builds.selectRun", { number: row.original.number })}
          checked={selected.has(row.original.number)}
          onCheckedChange={(v) => toggle([row.original.number], v === true)}
        />
      ),
    },
    {
      id: "number",
      accessorKey: "number",
      header: t("builds.col.number"),
      cell: ({ row }) => (
        <Link
          className="font-medium tabular-nums underline-offset-4 hover:underline"
          to={withScope(buildPath(name, row.original.number), project)}
          aria-label={t("builds.run.open", { name, number: row.original.number })}
        >
          #{row.original.number}
        </Link>
      ),
    },
    {
      id: "started",
      accessorFn: (r) => Date.parse(r.started ?? "") || 0,
      header: t("builds.col.started"),
      cell: ({ row }) => <span className="whitespace-nowrap">{formatDate(row.original.started, locale)}</span>,
    },
    {
      id: "status",
      enableSorting: false,
      header: t("builds.col.status"),
      cell: ({ row }) =>
        infoCell(row.original, (info) => {
          const s = latestStatus(info);
          return s ? (
            <Badge variant="secondary" title={s.repository ? t("builds.status.in", { repo: s.repository }) : undefined}>
              {s.status}
            </Badge>
          ) : (
            <span className="text-muted-foreground">{t("builds.status.none")}</span>
          );
        }),
    },
    {
      id: "ci",
      enableSorting: false,
      header: t("builds.col.ci"),
      cell: ({ row }) =>
        infoCell(row.original, (info) => {
          const ci = ciServer(info);
          if (!ci.name && !ci.url) return <None />;
          return (
            <span className="flex flex-wrap items-center gap-2">
              {ci.name ? <span>{ci.name}</span> : null}
              {ci.url ? (
                <a
                  href={ci.url}
                  target="_blank"
                  rel="noreferrer noopener"
                  className="inline-flex items-center gap-1 text-primary underline-offset-4 hover:underline"
                  aria-label={t("builds.ci.open", { number: row.original.number })}
                >
                  <ExternalLink aria-hidden="true" className="size-3.5" />
                  {t("builds.ci.link")}
                </a>
              ) : null}
            </span>
          );
        }),
    },
  ];

  const back = (
    <Button asChild variant="ghost" size="sm" className="self-start">
      <Link to={withScope("/builds", project)}>
        <ArrowLeft aria-hidden="true" />
        {t("builds.back")}
      </Link>
    </Button>
  );

  const notFound = runsQuery.isError && runsQuery.error instanceof ApiError && runsQuery.error.status === 404;
  let body;
  if (runsQuery.isPending) body = <Loading />;
  else if (notFound) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("builds.notFound", { name })}</EmptyTitle>
          <EmptyDescription>{project ? t("builds.notFound.project", { project }) : t("builds.notFound.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{back}</EmptyContent>
      </Empty>
    );
  } else if (runsQuery.isError) body = <ErrorState error={runsQuery.error} onRetry={() => void runsQuery.refetch()} />;
  else if (runs.length === 0) {
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("builds.runs.empty")}</EmptyTitle>
          <EmptyDescription>{t("builds.runs.empty.hint")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  } else {
    body = (
      <>
        <div role="toolbar" aria-label={t("builds.selection")} className="flex flex-wrap items-center gap-2">
          <span className="text-sm text-muted-foreground" aria-live="polite">
            {t("builds.selected", { count: chosen.length, total: runs.length })}
          </span>
          <Button type="button" variant="outline" size="sm" disabled={chosen.length === 0} onClick={() => navigate(releaseBundleFromBuild(name, chosen, project))}>
            <Package aria-hidden="true" />
            {t("builds.createBundle")}
          </Button>
          {isAdmin ? (
            <Button type="button" variant="destructive" size="sm" disabled={chosen.length === 0} onClick={() => setDialog({ kind: "delete", numbers: chosen })}>
              <Trash2 aria-hidden="true" />
              {t("builds.delete")}
            </Button>
          ) : null}
        </div>
        <DataTable columns={columns} data={pageRows} getRowId={(r) => r.number} maxHeight="65vh" emptyLabel={t("builds.runs.empty")} />
        <PagePagination page={page} pages={pages} label={t("builds.pagination")} replace />
      </>
    );
  }

  const adminMenu =
    isAdmin && runsQuery.isSuccess && runs.length > 0 ? (
      <DropdownMenu modal={false}>
        <DropdownMenuTrigger asChild>
          <Button type="button" variant="outline">
            <MoreHorizontal aria-hidden="true" />
            {t("builds.more")}
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuItem onSelect={() => setDialog({ kind: "rename" })}>{t("builds.rename")}</DropdownMenuItem>
          <DropdownMenuItem onSelect={() => setDialog({ kind: "retention" })}>{t("builds.retention")}</DropdownMenuItem>
          <DropdownMenuItem variant="destructive" onSelect={() => setDialog({ kind: "delete", numbers: runs.map((r) => r.number) })}>
            {t("builds.deleteAll")}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    ) : null;

  const close = () => setDialog(undefined);
  return (
    <section className="flex flex-col gap-4">
      {back}
      <PageHeading
        title={name}
        description={
          <span className="flex flex-wrap items-center gap-2">
            {t("builds.page.description")}
            {project ? <Badge variant="secondary">{project}</Badge> : null}
          </span>
        }
        actions={adminMenu}
      />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      {body}
      {dialog?.kind === "delete" ? (
        <DeleteRunsDialog
          name={name}
          numbers={dialog.numbers}
          all={dialog.numbers.length === runs.length}
          project={project}
          onClose={close}
          onDeleted={(message) => {
            close();
            if (dialog.numbers.length === runs.length) {
              navigate(withScope("/builds", project), { state: { status: message } });
              return;
            }
            setSelected(new Set());
            setStatus(message);
          }}
        />
      ) : null}
      {dialog?.kind === "rename" ? (
        <RenameBuildDialog
          name={name}
          existing={(others.data ?? []).map((b) => b.name)}
          project={project}
          onClose={close}
          onRenamed={(to) => {
            close();
            navigate(withScope(buildPath(to), project), { state: { status: t("builds.rename.done", { from: name, to }) } });
          }}
        />
      ) : null}
      {dialog?.kind === "retention" ? (
        <RetentionDialog
          name={name}
          runs={runs.length}
          project={project}
          onClose={close}
          onDone={(message) => {
            close();
            setSelected(new Set());
            setStatus(message);
          }}
        />
      ) : null}
    </section>
  );
}
