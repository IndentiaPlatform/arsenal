/**
 * This instance on the left, the instances it exchanges with on the right,
 * and between them a line per direction with the speed on it. On a narrow
 * screen the instances stand below each other and the speeds move into the
 * card of the other instance.
 */
import { ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Server } from "lucide-react";
import { StatusBadge, type StatusBadgeVariant } from "@indentia/ui/ops/kpi";
import { Card } from "@indentia/ui/primitives/card";
import type { LiveTransfer, TransferPeer } from "../api";
import { useI18n } from "../i18n/i18n";
import { formatDate } from "../packages/PackagesPage";
import { formatBytes, formatCount } from "./metricsModel";
import { formatBandwidth, hostOf, isPaused, totalSpeed, type TransferNode } from "./transfersModel";

const STATUS: Record<TransferPeer["status"], StatusBadgeVariant> = {
  online: "success",
  syncing: "info",
  degraded: "warning",
  offline: "critical",
};

export const SEND_COLOR = "var(--ar-blue)";
export const RECEIVE_COLOR = "var(--ar-green)";

function Lane({ to, transfers }: { to: "peer" | "here"; transfers: LiveTransfer[] }) {
  const { t } = useI18n();
  const busy = transfers.length > 0;
  const color = busy ? (to === "peer" ? SEND_COLOR : RECEIVE_COLOR) : "var(--border)";
  const Wide = to === "peer" ? ArrowRight : ArrowLeft;
  const Narrow = to === "peer" ? ArrowUp : ArrowDown;
  const line = <span className={`hidden h-0 flex-1 md:block ${busy ? "border-t-2" : "border-t border-dashed"}`} style={{ borderColor: color }} />;
  return (
    <div className="flex items-center gap-2 text-xs" data-lane={to} data-busy={busy}>
      {to === "here" ? <Wide aria-hidden="true" className="hidden size-4 shrink-0 md:block" style={{ color }} /> : null}
      {line}
      <Narrow aria-hidden="true" className="size-4 shrink-0 md:hidden" style={{ color }} />
      <span className="sr-only">{t(to === "peer" ? "transfers.sending" : "transfers.receiving")}:</span>
      <span className={busy ? "font-medium tabular-nums" : "text-muted-foreground"}>
        {busy ? `${formatBytes(totalSpeed(transfers))}/s` : t("transfers.map.idle")}
      </span>
      {line}
      {to === "peer" ? <Wide aria-hidden="true" className="hidden size-4 shrink-0 md:block" style={{ color }} /> : null}
    </div>
  );
}

function PeerCard({ node, now }: { node: TransferNode; now: string }) {
  const { t, locale } = useI18n();
  const { peer, counts } = node;
  const cap = peer ? formatBandwidth(peer.max_bandwidth_bps) : undefined;
  const n = (v: number) => formatCount(v, locale);
  return (
    <Card className="min-w-0 gap-2 p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="min-w-0 font-semibold break-words">{node.name ?? t("transfers.unknownSender")}</h3>
        {peer ? (
          <StatusBadge variant={STATUS[peer.status] ?? "neutral"} textCase="normal">
            {t(`transfers.status.${peer.status}`)}
          </StatusBadge>
        ) : (
          <StatusBadge textCase="normal">{t("transfers.map.senderOnly")}</StatusBadge>
        )}
      </div>
      {peer ? <p className="font-mono text-xs break-all text-muted-foreground">{hostOf(peer.endpoint_url)}</p> : null}
      {peer && isPaused(peer, now) ? (
        <p className="text-xs text-tone-amber-fg">{t("transfers.map.paused", { time: formatDate(peer.backoff_until ?? undefined, locale) })}</p>
      ) : null}
      {peer && peer.status === "offline" ? (
        <p className="text-xs text-muted-foreground">{t("transfers.map.lastSeen", { time: formatDate(peer.last_heartbeat_at ?? undefined, locale) })}</p>
      ) : null}
      {peer ? (
        <p className="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
          {counts ? (
            <>
              <span>{t("transfers.map.waiting", { count: n(counts.waiting) })}</span>
              <span className={counts.failed > 0 ? "font-medium text-[var(--danger)]" : undefined}>{t("transfers.map.failed", { count: n(counts.failed) })}</span>
            </>
          ) : null}
          <span>{cap ? t("transfers.map.cap", { cap }) : t("transfers.map.noCap")}</span>
        </p>
      ) : null}
    </Card>
  );
}

export function TransferMap({ instance, nodes, now }: { instance: string; nodes: TransferNode[]; now: string }) {
  const { t } = useI18n();
  return (
    <div className="grid gap-3 md:grid-cols-[minmax(10rem,14rem)_1fr] md:gap-0">
      <Card className="items-start justify-center gap-1 p-4">
        <Server aria-hidden="true" className="size-5 text-muted-foreground" />
        <p className="font-semibold break-words">{instance}</p>
        <p className="text-xs text-muted-foreground">{t("transfers.map.here")}</p>
      </Card>
      <ul className="flex min-w-0 flex-col gap-3" aria-label={t("transfers.map.others")}>
        {nodes.map((node) => (
          <li key={node.id} className="grid min-w-0 gap-2 md:grid-cols-[minmax(10rem,1fr)_minmax(16rem,26rem)] md:items-center md:gap-0">
            <div className="flex gap-4 px-1 md:flex-col md:gap-3 md:px-2">
              <Lane to="peer" transfers={node.sending} />
              <Lane to="here" transfers={node.receiving} />
            </div>
            <PeerCard node={node} now={now} />
          </li>
        ))}
      </ul>
    </div>
  );
}
