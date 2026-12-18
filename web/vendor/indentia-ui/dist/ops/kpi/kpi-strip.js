/** C009 KpiStrip — rij MetricCards met dividers boven een dashboard — ref 004/011/017/021/055 */
"use client";
import { jsx as _jsx } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
import { MetricCard } from "./metric-card.js";
export function KpiStrip({ metrics, dense, sticky, onMetricClick, className, }) {
    return (_jsx("div", { "data-slot": "kpi-strip", className: cn("flex items-stretch divide-x divide-border overflow-x-auto border-b border-border bg-card", sticky && "sticky top-0 z-20", className), children: metrics.map(({ id, ...metric }) => (_jsx(MetricCard, { ...metric, dense: dense, onClick: onMetricClick ? () => onMetricClick(id) : undefined, className: "flex-1" }, id))) }));
}
//# sourceMappingURL=kpi-strip.js.map