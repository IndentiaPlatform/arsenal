import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import {
  ArrowDown,
  ArrowUp,
  ArrowUpRight,
  Boxes,
  ChevronRight,
  ChevronsUpDown,
  Database,
  HardDrive,
  Layers,
  Plus,
  RefreshCw,
  Workflow,
} from "lucide-react";
import { Button } from "@indentia/ui/primitives/button";
import { artifactory, queries } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { repoClass } from "../artifacts/adapter";
import { ErrorState, Loading } from "../components/State";
import { recentBuilds } from "../builds/queries";
import { buildPath, byLastStarted } from "../builds/model";
import { useI18n } from "../i18n/i18n";
import { parseSize } from "../monitoring/monitoringModel";
import { GetStartedCard } from "./GetStartedCard";
import { RecentPublications } from "./RecentPublications";

type SortColumn = "name" | "type" | "format" | "storage";
type SortState = { column: SortColumn; direction: "asc" | "desc" };

const shades = ["var(--ar-blue)", "var(--ar-green)", "var(--ar-lilac)", "var(--ar-gold)", "var(--ar-hot)"];
const glyphs: Record<string, [string, number]> = {
  maven: ["M", 4],
  docker: ["D", 0],
  npm: ["n", 4],
  pypi: ["Py", 3],
  generic: ["G", 2],
  helm: ["H", 0],
  go: ["Go", 1],
  nuget: ["Nu", 2],
  cargo: ["Rs", 3],
};

export function OverviewPage() {
  const { t, locale } = useI18n();
  const nl = locale === "nl";
  const [project] = useProjectScope();
  const me = useQuery(queries.me());
  const ping = useQuery({ queryKey: ["system", "ping"], queryFn: artifactory.ping, retry: false });
  const version = useQuery({ ...queries.version(), retry: false });
  const repos = useQuery(queries.repositories(project ? { project } : {}));
  const isAdmin = me.data?.is_admin === true;
  const storage = useQuery({ ...queries.storageInfo(), enabled: isAdmin });
  const builds = useQuery(recentBuilds(project, 5));
  const [choice, choose] = useState<{ project?: string; kind: string }>();
  const [sort, setSort] = useState<SortState>({ column: "storage", direction: "desc" });
  const name = me.data?.display_name || me.data?.username || "";
  const list = repos.data?.items ?? [];
  const keys = project ? list.filter((r) => repoClass(r) !== "virtual").map((r) => r.key) : undefined;
  const showPublications = repos.isSuccess && (keys ?? list).length > 0;
  const publications = useQuery({
    queryKey: ["packages", "recent", me.data?.username, project, keys],
    queryFn: ({ signal }) => artifactory.recentReleases({ repos: keys, limit: 15 }, signal),
    enabled: showPublications,
    staleTime: 30_000,
    refetchInterval: (query) => query.state.data?.refreshing ? 15_000 : 60_000,
    retry: false,
  });
  const all = [ping, version, repos, builds, ...(isAdmin ? [storage] : []), ...(showPublications ? [publications] : [])];
  const repoCount = repos.data ? (repos.data.total ?? list.length) : undefined;
  const computedAt = storage.data?.computedAt;
  const bins = storage.data?.binariesSummary;
  const files = storage.data?.fileStoreSummary;
  const stats = new Map(isAdmin ? storage.data?.repositoriesSummaryList?.map((row) => [row.repoKey, row]) : []);
  const reportedSize = (k: string) => stats.get(k)?.usedSpaceInBytes ?? parseSize(stats.get(k)?.usedSpace);
  const size = (k: string) => reportedSize(k) ?? 0;
  const kindLabel = (k: string) => k.slice(0, 1) + k.slice(1).toLowerCase();
  const ordered = [...list].sort((a, b) => {
    let primary = 0;
    if (sort.column === "name") primary = a.key.localeCompare(b.key);
    else if (sort.column === "type") primary = kindLabel(a.type).localeCompare(kindLabel(b.type));
    else if (sort.column === "format") primary = (a.packageType ?? "").localeCompare(b.packageType ?? "");
    else primary = size(a.key) - size(b.key);
    if (primary === 0) return a.key.localeCompare(b.key);
    return sort.direction === "asc" ? primary : -primary;
  });
  const max = list.reduce((highest, r) => Math.max(highest, size(r.key)), 0);
  const kinds = [...new Set(list.map((r) => r.type))].sort();
  const selected = choice?.project === project && choice && kinds.includes(choice.kind) ? choice.kind : undefined;
  const rows = ordered.filter((r) => !selected || r.type === selected).slice(0, 6);
  const recent = [...(builds.data ?? [])].sort(byLastStarted).slice(0, 5);
  const counts = kinds.map((k) => list.filter((r) => r.type === k).length);
  const sectors = counts.map((n, i) => {
    const start = (counts.slice(0, i).reduce((a, b) => a + b, 0) / list.length) * 360;
    const end = start + (n / list.length) * 360;
    return shades[i % shades.length] + " " + start + "deg " + end + "deg";
  });
  const toggleSort = (column: SortColumn) =>
    setSort((prev) =>
      prev.column === column
        ? { column, direction: prev.direction === "asc" ? "desc" : "asc" }
        : { column, direction: column === "storage" ? "desc" : "asc" },
    );
  const sortHeader = (column: SortColumn, label: string) => {
    const active = sort.column === column;
    const ariaSort = active ? (sort.direction === "asc" ? "ascending" : "descending") : "none";
    return (
      <th aria-sort={ariaSort}>
        <button
          type="button"
          className="ar-sort"
          data-active={active ? "true" : undefined}
          onClick={() => toggleSort(column)}
        >
          {label}
          {active ? (
            sort.direction === "asc" ? <ArrowUp aria-hidden="true" /> : <ArrowDown aria-hidden="true" />
          ) : (
            <ChevronsUpDown aria-hidden="true" />
          )}
        </button>
      </th>
    );
  };
  const formats = new Set(list.map((r) => r.packageType?.toLowerCase()).filter(Boolean)).size;
  const facts = [
    { label: t("overview.repositories"), icon: Database, value: repoCount, loading: repos.isPending },
    {
      label: t("overview.artifacts"),
      icon: Boxes,
      value: bins?.artifactsCount ?? bins?.itemsCount,
      loading: storage.isPending,
    },
    {
      label: t("overview.storageUsed"),
      icon: HardDrive,
      value: files?.usedSpace ?? bins?.binariesSize,
      loading: storage.isPending,
      extra: files?.totalSpace ? t("overview.storageOf", { total: files.totalSpace }) : undefined,
    },
    {
      label: nl ? "Pakketformaten" : "Package formats",
      icon: Layers,
      value: repos.data ? formats : undefined,
      loading: repos.isPending,
    },
  ].filter((_, i) => isAdmin || i === 0 || i === 3);
  const instance = nl ? "Hele instantie" : "Instance";
  const view = nl ? "Alle bekijken" : "View all";
  return (
    <section className="ar-stack">
      <div role="group" aria-label={t("overview.kpis")} aria-busy={all.some((q) => q.isFetching)} className="ar-stack">
        <div className="ar-line">
          <div>
            <div className="flex items-center gap-3 flex-wrap">
              <h1>{t("overview.title")}</h1>
              <span className="ar-pulse" data-ok={ping.isSuccess}>
                {ping.isPending ? "…" : t(ping.isSuccess ? "overview.online" : "overview.offline")}
              </span>
              <code className="ar-caption">{version.isPending ? "…" : (version.data?.version ?? "—")}</code>
            </div>
            {name && <p className="ar-caption mt-1">{t("overview.signedInAs", { name })}</p>}
          </div>
          <div className="flex gap-2">
            <Button
              variant="outline"
              aria-label={nl ? "Vernieuwen" : "Refresh"}
              disabled={all.some((q) => q.isFetching)}
              onClick={() => all.forEach((q) => void q.refetch())}
            >
              <RefreshCw />
            </Button>
            {isAdmin && (
              <Button asChild>
                <Link to={withScope("/admin/repositories/new/local", project)}>
                  <Plus />
                  {nl ? "Nieuwe repository" : "New repository"}
                </Link>
              </Button>
            )}
          </div>
        </div>
        <dl className="ar-facts ar-box" data-admin={isAdmin}>
          {facts.map(({ icon: Icon, label, value, extra, loading }, i) => (
            <div key={label}>
              <dt>
                <Icon style={{ color: shades[i] }} />
                {label}
                {project && <small>{isAdmin && (i === 1 || i === 2) ? instance : project}</small>}
              </dt>
              <dd title={isAdmin && (i === 1 || i === 2) && computedAt
                ? (nl ? "Berekend op " : "Calculated at ") + new Date(computedAt).toLocaleString(locale)
                : undefined}>
                <span>{loading ? "…" : (value ?? "—")}</span>
                {extra && <small>{extra}</small>}
              </dd>
            </div>
          ))}
        </dl>
      </div>
      {repos.isError && <ErrorState error={repos.error} onRetry={() => repos.refetch()} />}
      {isAdmin && storage.isError && <ErrorState error={storage.error} onRetry={() => storage.refetch()} />}
      {showPublications && (
        <RecentPublications key={project} query={publications} project={project} />
      )}
      {repoCount === 0 ? (
        <div className="ar-blank">
          <Database />
          <h2>{t(project ? "overview.empty.project" : "overview.empty.title")}</h2>
          <p>{t("overview.empty.description")}</p>
          {isAdmin && (
            <Link className="text-primary" to={withScope("/admin/repositories", project)}>
              {t("onboarding.step.repository")}
            </Link>
          )}
        </div>
      ) : (
        !!list.length && (
          <div className="ar-overview">
            <div className="ar-box">
              <header className="ar-line">
                <h2>
                  {t("overview.repositories")}
                  {selected ? " · " + kindLabel(selected) : ""}
                </h2>
                <Link className="ar-more" to={withScope(isAdmin ? "/admin/repositories" : "/artifacts", project)}>
                  {view}
                  <ArrowUpRight />
                </Link>
              </header>
              <div className="ar-table">
                <table>
                  <thead>
                    <tr>
                      {sortHeader("name", nl ? "Naam" : "Name")}
                      {sortHeader("type", "Type")}
                      {sortHeader("format", nl ? "Formaat" : "Format")}
                      {isAdmin && sortHeader("storage", nl ? "Opslag" : "Storage")}
                    </tr>
                  </thead>
                  <tbody>
                    {rows.map((r) => {
                      const [mark, index] = glyphs[r.packageType?.toLowerCase()] ?? [
                        r.packageType?.slice(0, 2) || "·",
                        0,
                      ];
                      const stat = stats.get(r.key);
                      return (
                        <tr key={r.key}>
                          <td>
                            <Link
                              className="ar-repolink"
                              to={withScope("/artifacts/" + encodeURIComponent(r.key) + "/", project)}
                            >
                              <span style={{ color: shades[index] }} aria-hidden="true">
                                {mark}
                              </span>
                              {r.key}
                            </Link>
                          </td>
                          <td className="ar-caption">{kindLabel(r.type)}</td>
                          <td className="ar-caption">{r.packageType}</td>
                          {isAdmin && (
                            <td>
                              <div className="ar-meter">
                                {max > 0 && reportedSize(r.key) !== undefined && (
                                  <meter min={0} max={max} value={size(r.key)} aria-label={r.key} />
                                )}
                                <span>{stat?.usedSpace ?? "—"}</span>
                              </div>
                            </td>
                          )}
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            </div>
            <div className="ar-box ar-mix">
              <header>
                <h2>{nl ? "Repositorytypen" : "Repository types"}</h2>
              </header>
              <div className="ar-breakdown">
                <div
                  aria-hidden="true"
                  className="ar-ring"
                  style={{ background: "conic-gradient(" + sectors.join(",") + ")" }}
                >
                  <div>
                    <b>{list.length}</b>
                    <small>{nl ? "Totaal" : "Total"}</small>
                  </div>
                </div>
                <div className="ar-key">
                  {kinds.map((kind, i) => (
                    <button
                      key={kind}
                      aria-pressed={kind === selected}
                      onClick={() => choose(kind === selected ? undefined : { kind, project })}
                    >
                      <i style={{ background: shades[i % shades.length] }} />
                      {kindLabel(kind)}
                      <b>{counts[i]}</b>
                      <span>{Math.round((counts[i] / list.length) * 100)}%</span>
                    </button>
                  ))}
                </div>
              </div>
            </div>
          </div>
        )
      )}
      <div className="ar-box">
        <header className="ar-line">
          <h2>
            {nl ? "Recente builds" : "Recent builds"}{" "}
            <small className="ar-caption font-normal">
              · {project ?? (nl ? "standaardrepository" : "default repository")}
            </small>
          </h2>
          <Link to={withScope("/builds", project)} className="ar-more">
            {view}
            <ArrowUpRight />
          </Link>
        </header>
        {builds.isError ? (
          <ErrorState error={builds.error} onRetry={() => builds.refetch()} />
        ) : builds.isPending ? (
          <Loading />
        ) : recent.length === 0 ? (
          <p className="ar-pad">{nl ? "Geen builds gevonden." : "No builds found."}</p>
        ) : (
          recent.map((b) => (
            <Link className="ar-build" key={b.name} to={withScope(buildPath(b.name), b.project)}>
              <Workflow />
              {b.name}
              <time>
                {b.lastStarted && Number.isFinite(Date.parse(b.lastStarted))
                  ? new Date(b.lastStarted).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" })
                  : "—"}
              </time>
              <ChevronRight />
            </Link>
          ))
        )}
      </div>
      {isAdmin && repos.isSuccess && <GetStartedCard hasRepositories={(repoCount ?? 0) > 0} />}
    </section>
  );
}
