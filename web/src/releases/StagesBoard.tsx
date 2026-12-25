/**
 * Stages board (task 8.4): the **Stages board** tab of a release bundle. One
 * column per stage of the lifecycle (global or the header project's) plus
 * *Unassigned* for versions not promoted yet; a card shows the version, its
 * status, its latest promotion and its tag. Selecting a card shows it below
 * the board with Open version and, for admins, Promote… (New promotion
 * dialog) and Roll back. `KanbanBoard` has no drag and drop (see UI-GAPS),
 * so promoting goes through the selected card.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import { KanbanBoard, TagChip, type KanbanColumn } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { ApiError } from "../api";
import type { ReleaseBundleRecord } from "../api/types";
import { withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { bundlePath, statusVariant } from "./model";
import { PromoteDialog } from "./PromoteDialog";
import { bundleKeys, bundlePromotions, lifecycleOf } from "./queries";
import { PartError, useStatusLabel } from "./ReleaseBundlesPage";
import { boardColumns, canPromote, latestPromotions, lifecycleStages, UNASSIGNED } from "./stagesModel";
import { RollbackDialog } from "./VersionDialogs";

const tone = (status?: string) => {
  const s = (status ?? "").toUpperCase();
  if (s === "FAILED") return "red" as const;
  if (s && s !== "COMPLETED") return "amber" as const;
  return "teal" as const;
};

export function StagesBoard({ name, project, versions, isAdmin }: { name: string; project?: string; versions: ReleaseBundleRecord[]; isAdmin: boolean }) {
  const { t, locale } = useI18n();
  const statusLabel = useStatusLabel();
  const client = useQueryClient();
  const lifecycle = useQuery(lifecycleOf(project));
  const promotions = useQuery(bundlePromotions(name, project));
  const [selected, setSelected] = useState<string>();
  const [dialog, setDialog] = useState<"promote" | "rollback" | null>(null);
  const [notice, setNotice] = useState("");

  // A lifecycle that is not there (404) is a lifecycle without stages.
  const missing = lifecycle.isError && lifecycle.error instanceof ApiError && lifecycle.error.status === 404;
  if (lifecycle.isPending) return <Loading />;
  if (lifecycle.isError && !missing) return <ErrorState error={lifecycle.error} onRetry={() => void lifecycle.refetch()} />;
  const stages = missing ? [] : lifecycleStages(lifecycle.data);

  if (versions.length === 0) {
    return (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("stages.empty")}</EmptyTitle>
          <EmptyDescription>{t("stages.empty.hint")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  }

  const latest = latestPromotions(promotions.data ?? []);
  const subtitle = (v: ReleaseBundleRecord) => {
    const p = latest.get(v.release_bundle_version);
    const status = statusLabel(v.status);
    return p && v.current_stage ? `${status} · ${t("stages.promoted", { date: formatDate(p.created ?? (p.created_millis ? new Date(p.created_millis).toISOString() : undefined), locale) })}` : status;
  };
  const columns: KanbanColumn[] = boardColumns(versions, stages).map((c) => ({
    id: c.id,
    title: c.id === UNASSIGNED ? t("stages.unassigned") : c.id,
    count: c.versions.length,
    description: c.id === UNASSIGNED ? t("stages.unassigned.hint") : c.outside ? t("stages.outside") : undefined,
    cards: c.versions.map((v) => ({
      id: v.release_bundle_version,
      title: v.release_bundle_version,
      subtitle: subtitle(v),
      tags: v.tag ? [v.tag] : undefined,
      tone: tone(v.status),
    })),
  }));
  const picked = versions.find((v) => v.release_bundle_version === selected);
  const target = picked ? { name, version: picked.release_bundle_version, project } : undefined;
  const changed = (message: string) => {
    setDialog(null);
    setNotice(message);
    void client.invalidateQueries({ queryKey: bundleKeys.all });
  };

  return (
    <div className="flex flex-col gap-3">
      <p className="text-sm text-muted-foreground">{t(isAdmin ? "stages.hint.admin" : "stages.hint")}</p>
      {stages.length === 0 ? (
        <Alert role="status">
          <AlertTitle>{t("stages.none")}</AlertTitle>
          <AlertDescription>{project ? t("stages.none.project", { project }) : t("stages.none.hint")}</AlertDescription>
        </Alert>
      ) : null}
      {promotions.isError ? <PartError text={t("stages.promotions.error")} onRetry={() => void promotions.refetch()} /> : null}
      <p role="status" className="text-sm text-muted-foreground empty:hidden">
        {notice}
      </p>
      <div role="group" aria-label={t("stages.board")}>
        <KanbanBoard columns={columns} selectedCardId={selected} onCardSelect={(id) => setSelected((s) => (s === id ? undefined : id))} />
      </div>
      {picked && target ? (
        <Card aria-label={t("stages.selected")} role="region">
          <CardHeader>
            <CardTitle>{t("bundleVersion.title", { name, version: picked.release_bundle_version })}</CardTitle>
            <CardDescription className="flex flex-wrap items-center gap-2">
              {picked.status ? (
                <StatusBadge variant={statusVariant(picked.status)} textCase="normal">
                  {statusLabel(picked.status)}
                </StatusBadge>
              ) : null}
              <span>{picked.current_stage ? t("stages.in", { stage: picked.current_stage }) : t("stages.unassigned")}</span>
              {picked.tag ? <TagChip label={picked.tag} /> : null}
            </CardDescription>
            <CardAction>
              <Button variant="ghost" size="sm" onClick={() => setSelected(undefined)}>
                {t("stages.deselect")}
              </Button>
            </CardAction>
          </CardHeader>
          <CardContent className="flex flex-wrap items-center gap-2">
            <Button asChild variant="outline" size="sm">
              <Link to={withScope(bundlePath(name, picked.release_bundle_version), project)}>{t("stages.open")}</Link>
            </Button>
            {isAdmin ? (
              <>
                <Button size="sm" disabled={!canPromote(picked)} aria-describedby={canPromote(picked) ? undefined : "stages-promote-why"} onClick={() => setDialog("promote")}>
                  {t("stages.promote")}
                </Button>
                {picked.current_stage ? (
                  <Button size="sm" variant="outline" onClick={() => setDialog("rollback")}>
                    {t("bundleVersion.rollback.menu", { stage: picked.current_stage })}
                  </Button>
                ) : null}
                {canPromote(picked) ? null : (
                  <span id="stages-promote-why" className="text-xs text-muted-foreground">
                    {t("stages.promote.notReady")}
                  </span>
                )}
              </>
            ) : null}
          </CardContent>
        </Card>
      ) : null}
      {dialog === "promote" && target ? (
        <PromoteDialog
          target={target}
          current={picked?.current_stage}
          stages={stages}
          onClose={() => setDialog(null)}
          onPromoted={() => void client.invalidateQueries({ queryKey: bundleKeys.all })}
        />
      ) : null}
      {dialog === "rollback" && target && picked?.current_stage ? (
        <RollbackDialog target={target} stage={picked.current_stage} onClose={() => setDialog(null)} onDone={changed} />
      ) : null}
    </div>
  );
}
