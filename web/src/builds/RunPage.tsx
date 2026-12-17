/**
 * `/builds/:name/:number` (task 7.2): one run of a build. Header with start,
 * duration, build tool, CI server and build URL; tabs (in `?tab=`) for the
 * published modules, environment, VCS, issues, raw build-info JSON, the diff
 * against another run, the release history and evidence. Everyone can
 * download the run's artifacts as a zip; admins can promote the run.
 */
import { useMutation, useQuery } from "@tanstack/react-query";
import { ArrowLeft, Download, PackagePlus, Rocket } from "lucide-react";
import { useState } from "react";
import { Link, useParams, useSearchParams } from "react-router";
import { MetadataPanel, type MetadataField } from "@indentia/ui/ops/data";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { ApiError, queries } from "../api";
import { builds } from "../api/builds";
import { useProjectScope, withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { messageOf } from "../users/UserSheet";
import { releaseBundleFromBuild } from "./BuildPage";
import { buildPath, latestStatus } from "./model";
import { PromoteDialog } from "./PromoteDialog";
import { EVIDENCE_PARAM, EvidenceTab } from "../evidence/EvidenceTab";
import { entityEvidence } from "../evidence/queries";
import { buildRun } from "./queries";
import { agentLabel, formatDuration, RUN_TABS, runTab, webLink } from "./runModel";
import { DiffTab, EnvironmentTab, HistoryTab, IssuesTab, JsonTab, ModulesTab, saveFile, VcsTab } from "./RunTabs";

export function RunRoute() {
  const { name = "", number = "" } = useParams();
  return <RunPage key={`${name}/${number}`} name={name} number={number} />;
}

export function RunPage({ name, number }: { name: string; number: string }) {
  const { t, locale } = useI18n();
  const [project] = useProjectScope();
  const [params, setParams] = useSearchParams();
  const me = useQuery(queries.me());
  const isAdmin = !!me.data?.is_admin;
  const run = useQuery(buildRun(name, number, project));
  const [promoting, setPromoting] = useState(false);
  const [status, setStatus] = useState("");
  // The evidence tab reads the run's evidence: only on a server that routes it.
  const shownTabs = RUN_TABS.filter((v) => v !== "evidence" || served("GET /evidence/api/v1/entity/:p/:p"));
  const asked = runTab(params.get("tab"));
  const tab = shownTabs.includes(asked) ? asked : "modules";
  const download = useMutation({
    mutationFn: () => builds.archive({ buildName: name, buildNumber: number, archiveType: "zip", project }),
    onSuccess: (blob) => {
      saveFile(blob, `${name}-${number}.zip`);
      setStatus(t("builds.run.download.done", { name, number }));
    },
  });

  const setTab = (v: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (v === "modules") p.delete("tab");
        else p.set("tab", v);
        if (v !== "evidence") p.delete(EVIDENCE_PARAM);
        return p;
      },
      { replace: true },
    );

  const back = (
    <Button asChild variant="ghost" size="sm" className="self-start">
      <Link to={withScope(buildPath(name), project)}>
        <ArrowLeft aria-hidden="true" />
        {t("builds.run.back", { name })}
      </Link>
    </Button>
  );
  const title = t("builds.run.title", { name, number });

  if (run.isPending) {
    return (
      <section className="flex flex-col gap-4">
        {back}
        <PageHeading title={title} />
        <Loading />
      </section>
    );
  }
  if (run.isError) {
    const notFound = run.error instanceof ApiError && run.error.status === 404;
    return (
      <section className="flex flex-col gap-4">
        {back}
        <PageHeading title={title} />
        {notFound ? (
          <Empty className="border">
            <EmptyHeader>
              <EmptyTitle>{t("builds.run.notFound", { name, number })}</EmptyTitle>
              <EmptyDescription>{project ? t("builds.notFound.project", { project }) : t("builds.run.notFound.hint")}</EmptyDescription>
            </EmptyHeader>
            <EmptyContent>{back}</EmptyContent>
          </Empty>
        ) : (
          <ErrorState error={run.error} onRetry={() => void run.refetch()} />
        )}
      </section>
    );
  }

  const info = run.data;
  const latest = latestStatus(info);
  const ciUrl = webLink(info.url);
  const fields: MetadataField[] = [
    { label: t("builds.col.started"), value: formatDate(info.started, locale) },
    { label: t("builds.run.duration"), value: formatDuration(info.durationMillis) ?? "—" },
    { label: t("builds.run.tool"), value: agentLabel(info.buildAgent) ?? "—" },
    { label: t("builds.col.ci"), value: agentLabel(info.agent) ?? "—" },
    { label: t("builds.run.url"), value: info.url || "—", href: ciUrl, copyable: !!info.url },
    ...(info.principal ? [{ label: t("builds.run.principal"), value: info.principal }] : []),
  ];

  const actions = (
    <div className="flex flex-wrap gap-2">
      <Button type="button" variant="outline" disabled={download.isPending} onClick={() => download.mutate()}>
        <Download aria-hidden="true" />
        {download.isPending ? t("builds.run.download.busy") : t("builds.run.download")}
      </Button>
      <Button asChild variant="outline">
        <Link to={releaseBundleFromBuild(name, [number], project)}>
          <PackagePlus aria-hidden="true" />
          {t("builds.createBundle")}
        </Link>
      </Button>
      {isAdmin ? (
        <Button type="button" onClick={() => setPromoting(true)}>
          <Rocket aria-hidden="true" />
          {t("builds.promote")}
        </Button>
      ) : null}
    </div>
  );

  const panel = (v: (typeof RUN_TABS)[number]) => {
    switch (v) {
      case "modules":
        return <ModulesTab name={name} number={number} info={info} project={project} />;
      case "environment":
        return <EnvironmentTab info={info} />;
      case "vcs":
        return <VcsTab info={info} />;
      case "issues":
        return <IssuesTab info={info} />;
      case "json":
        return <JsonTab name={name} number={number} info={info} project={project} />;
      case "diff":
        return <DiffTab name={name} number={number} project={project} />;
      case "history":
        return <HistoryTab info={info} />;
      case "evidence":
        return (
          <EvidenceTab
            label={t("evidence.tab")}
            isAdmin={isAdmin}
            emptyHint={t("builds.run.evidence.empty.hint")}
            sources={[{ query: entityEvidence("build", `${name}:${number}`, project), subject: `${name} #${number}` }]}
          />
        );
    }
  };

  return (
    <section className="flex flex-col gap-4">
      {back}
      <PageHeading
        title={title}
        description={
          <span className="flex flex-wrap items-center gap-2">
            {latest ? <Badge variant="secondary">{latest.status}</Badge> : <span className="text-muted-foreground">{t("builds.status.none")}</span>}
            {project ? <Badge variant="outline">{project}</Badge> : null}
          </span>
        }
        actions={actions}
      />
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {status}
      </p>
      {download.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{t("builds.run.download.error", { message: messageOf(download.error) })}</AlertDescription>
        </Alert>
      ) : null}
      <MetadataPanel sections={[{ id: "run", title: t("builds.run.details"), fields }]} className="max-w-3xl" />
      <Tabs value={tab} onValueChange={setTab}>
        <TabsList variant="line" aria-label={t("builds.run.tabs")} className="flex-wrap">
          {shownTabs.map((v) => (
            <TabsTrigger key={v} value={v}>
              {t(`builds.run.tab.${v}` as MessageKey)}
            </TabsTrigger>
          ))}
        </TabsList>
        {shownTabs.map((v) => (
          <TabsContent key={v} value={v} className="pt-4">
            {tab === v ? panel(v) : null}
          </TabsContent>
        ))}
      </Tabs>
      {promoting ? (
        <PromoteDialog
          name={name}
          number={number}
          project={project}
          onClose={() => setPromoting(false)}
          onDone={(message) => {
            setPromoting(false);
            setStatus(message);
          }}
        />
      ) : null}
    </section>
  );
}
