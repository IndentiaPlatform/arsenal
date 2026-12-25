import * as React from "react";
import { type StatusBadgeVariant } from "./status-badge.js";
export type PipelineStageAlertTone = Extract<StatusBadgeVariant, "warning" | "critical" | "info" | "success" | "neutral">;
export type PipelineStageAlert = {
    /** Bv. "8 TO REVIEW", "1 AT RISK", "248 TODAY". */
    label: string;
    tone?: PipelineStageAlertTone;
};
export type PipelineKpiStage = {
    id: string;
    /** Uppercase fase-label, bv. "BOM", "POS". */
    label: string;
    value: React.ReactNode;
    /** Bv. "1 staged · 17 approved". */
    subLabel?: string;
    /** Uitleg van de fase, getoond bij hover en toetsenbordfocus. */
    description?: string;
    alertBadge?: PipelineStageAlert;
    /** Markeert de fase met een warning-ring (at-risk). */
    atRisk?: boolean;
};
export type PipelineKpiStripProps = {
    stages: PipelineKpiStage[];
    onStageClick?: (id: string) => void;
    className?: string;
};
export declare function PipelineKpiStrip({ stages, onStageClick, className, }: PipelineKpiStripProps): React.JSX.Element;
//# sourceMappingURL=pipeline-kpi-strip.d.ts.map