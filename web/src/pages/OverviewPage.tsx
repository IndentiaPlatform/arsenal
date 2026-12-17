import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import { KpiStrip } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { artifactory, queries } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { ErrorState } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { GetStartedCard } from "./GetStartedCard";

const PENDING = "…";
const MISSING = "—";

export function OverviewPage() {
  const { t } = useI18n();
  const [project] = useProjectScope();
  const me = useQuery(queries.me());
  const ping = useQuery({ queryKey: ["system", "ping"], queryFn: artifactory.ping, retry: false });
  const version = useQuery({ ...queries.version(), retry: false });
  const repos = useQuery(queries.repositories(project ? { project } : {}));
  const storage = useQuery(queries.storageInfo());

  const isAdmin = me.data?.is_admin === true;
  const name = me.data?.display_name || me.data?.username || "";
  const repoCount = repos.data ? (repos.data.total ?? repos.data.items.length) : undefined;
  const value = (pending: boolean, v: string | undefined) => (pending ? PENDING : (v ?? MISSING));
  const bins = storage.data?.binariesSummary;
  const files = storage.data?.fileStoreSummary;

  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("overview.title")}
        description={name ? t("overview.signedInAs", { name }) : undefined}
      />
      {isAdmin && repos.isSuccess ? <GetStartedCard hasRepositories={(repoCount ?? 0) > 0} /> : null}
      <div role="group" aria-label={t("overview.kpis")} aria-busy={ping.isPending || repos.isPending || storage.isPending}>
        <KpiStrip
          className="rounded-md border"
          metrics={[
            {
              id: "status",
              label: t("overview.status"),
              value: ping.isPending ? PENDING : ping.isSuccess ? t("overview.online") : t("overview.offline"),
            },
            { id: "version", label: t("overview.version"), value: value(version.isPending, version.data?.version) },
            {
              id: "repositories",
              label: t("overview.repositories"),
              value: value(repos.isPending, repoCount === undefined ? undefined : String(repoCount)),
            },
            {
              id: "artifacts",
              label: t("overview.artifacts"),
              value: value(storage.isPending, bins?.artifactsCount ?? bins?.itemsCount),
            },
            {
              id: "storage",
              label: t("overview.storageUsed"),
              value: value(storage.isPending, files?.usedSpace ?? bins?.binariesSize),
              subtitle: files?.totalSpace ? t("overview.storageOf", { total: files.totalSpace }) : undefined,
            },
          ]}
        />
      </div>
      {repos.isError ? <ErrorState error={repos.error} onRetry={() => repos.refetch()} /> : null}
      {storage.isError ? <ErrorState error={storage.error} onRetry={() => storage.refetch()} /> : null}
      {repoCount === 0 ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t(project ? "overview.empty.project" : "overview.empty.title")}</EmptyTitle>
            <EmptyDescription>{t("overview.empty.description")}</EmptyDescription>
          </EmptyHeader>
          {isAdmin ? (
            <EmptyContent>
              <Link to={withScope("/admin/repositories", project)} className="text-primary hover:underline">
                {t("onboarding.step.repository")}
              </Link>
            </EmptyContent>
          ) : null}
        </Empty>
      ) : null}
    </section>
  );
}
