/** Storage quota status of a project: badge, used of quota and a bar (task 6.1). */
import { formatBytes } from "@indentia/ui/file-browser";
import { ProgressBar, StatusBadge, type ProgressBarTone, type StatusBadgeVariant } from "@indentia/ui/ops/kpi";
import { useI18n } from "../i18n/i18n";
import { QUOTA_KEYS } from "./labels";
import { quotaStatus, type QuotaKind } from "./model";

const BADGE: Record<QuotaKind, StatusBadgeVariant> = { none: "neutral", ok: "success", near: "warning", over: "critical" };
const TONE: Record<QuotaKind, ProgressBarTone> = { none: "default", ok: "success", near: "warning", over: "critical" };

/** `used` undefined = usage not known (still loading or unreadable). */
export function QuotaMeter({ used, quota, bar = true }: { used?: number; quota?: number; bar?: boolean }) {
  const { t } = useI18n();
  if (used === undefined) {
    return <span className="text-sm text-muted-foreground">{quota ? t("projects.quota.ofUnknown", { quota: formatBytes(quota) }) : t("projects.quota.none")}</span>;
  }
  const status = quotaStatus(used, quota);
  return (
    <div className="flex min-w-40 flex-col gap-1">
      <div className="flex flex-wrap items-center gap-2">
        <StatusBadge variant={BADGE[status.kind]}>{t(QUOTA_KEYS[status.kind])}</StatusBadge>
        <span className="text-sm tabular-nums">
          {quota ? t("projects.quota.of", { used: formatBytes(used), quota: formatBytes(quota) }) : t("projects.quota.used", { used: formatBytes(used) })}
        </span>
      </div>
      {bar && quota ? <ProgressBar value={status.percent} tone={TONE[status.kind]} label={t("projects.quota.bar")} /> : null}
    </div>
  );
}
