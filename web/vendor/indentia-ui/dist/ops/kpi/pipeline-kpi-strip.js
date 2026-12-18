/** C010 PipelineKpiStrip — KPI-keten met pijl-connectors tussen fases (NSCALE BOM → … → INSTALL) — ref 004/005 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import * as React from "react";
import { ChevronRight } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Tooltip, TooltipContent, TooltipTrigger, } from "../../primitives/tooltip.js";
import { StatusBadge } from "./status-badge.js";
export function PipelineKpiStrip({ stages, onStageClick, className, }) {
    return (_jsx("div", { "data-slot": "pipeline-kpi-strip", className: cn("flex items-stretch gap-1 overflow-x-auto border-b border-border bg-card p-2", className), children: stages.map((stage, index) => {
            const Root = onStageClick ? "button" : "div";
            const stageCard = (_jsxs(Root, { type: onStageClick ? "button" : undefined, onClick: onStageClick ? () => onStageClick(stage.id) : undefined, tabIndex: stage.description && !onStageClick ? 0 : undefined, "data-at-risk": stage.atRisk || undefined, className: cn("flex min-w-28 flex-1 flex-col gap-0.5 rounded-md border border-border bg-background/40 px-3 py-1.5 text-left", onStageClick &&
                    "cursor-pointer outline-none transition-colors hover:bg-accent/50 focus-visible:ring-2 focus-visible:ring-ring", stage.description &&
                    !onStageClick &&
                    "cursor-help outline-none focus-visible:ring-2 focus-visible:ring-ring", stage.atRisk && "border-chart-4/50 ring-1 ring-chart-4/70"), children: [_jsxs("span", { className: "flex items-center justify-between gap-2", children: [_jsx("span", { className: "truncate text-[10px] font-semibold tracking-wider text-muted-foreground uppercase", children: stage.label }), stage.alertBadge ? (_jsx(StatusBadge, { size: "sm", variant: stage.alertBadge.tone ?? "neutral", children: stage.alertBadge.label })) : null] }), _jsx("span", { className: "text-xl font-semibold tracking-tight tabular-nums text-foreground", children: stage.value }), stage.subLabel ? (_jsx("span", { className: "truncate text-[10px] text-muted-foreground", children: stage.subLabel })) : null] }));
            return (_jsxs(React.Fragment, { children: [index > 0 ? (_jsx(ChevronRight, { className: "size-4 shrink-0 self-center text-muted-foreground", "aria-hidden": "true" })) : null, stage.description ? (_jsxs(Tooltip, { children: [_jsx(TooltipTrigger, { asChild: true, children: stageCard }), _jsx(TooltipContent, { side: "bottom", sideOffset: 6, className: "max-w-80 leading-relaxed", children: stage.description })] })) : (stageCard)] }, stage.id));
        }) }));
}
//# sourceMappingURL=pipeline-kpi-strip.js.map