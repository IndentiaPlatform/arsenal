import { StatusBadge } from "@indentia/ui/ops/kpi";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { MIRROR_TONE, mirrorState } from "../repositories/federationModel";

/** A federation state as a badge: the folded state's name and tone, or the server's word when unknown. */
export function MirrorStatus({ status }: { status: string | undefined }) {
  const { t } = useI18n();
  const s = mirrorState(status);
  return <StatusBadge variant={MIRROR_TONE[s]}>{s === "unknown" ? (status ?? "—") : t(`fed.state.${s}` as MessageKey)}</StatusBadge>;
}
