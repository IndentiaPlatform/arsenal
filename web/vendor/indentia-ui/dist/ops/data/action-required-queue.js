"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { ChevronRight, CircleAlert, TriangleAlert } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Badge } from "../../primitives/badge.js";
import { Button } from "../../primitives/button.js";
const severityRank = {
    critical: 0,
    warning: 1,
    info: 2,
};
const severityBadge = {
    critical: "bg-destructive/15 text-destructive",
    warning: "bg-chart-4/15 text-chart-4",
    info: "bg-chart-2/15 text-chart-2",
};
/**
 * C056 ActionRequiredQueue — escalatiewachtrij met "ACTION REQUIRED"-kop,
 * teller, severity-badges en per-item drilldown. Ref 016 (Hertz action
 * required modal), 055 (USDA Command Center action queue).
 */
export function ActionRequiredQueue({ items, onDrilldown, title = "Action required", sortBySeverity = true, className, }) {
    const sorted = sortBySeverity
        ? [...items].sort((a, b) => severityRank[a.severity] - severityRank[b.severity])
        : items;
    return (_jsxs("div", { className: cn("rounded-md border border-border bg-card", className), children: [_jsxs("div", { className: "flex items-center gap-2 border-b border-border px-2.5 py-2", children: [_jsx(TriangleAlert, { className: "size-3.5 text-destructive", "aria-hidden": true }), _jsx("span", { className: "text-[11px] font-bold uppercase tracking-wider text-foreground", children: title }), _jsx(Badge, { variant: "destructive", className: "ml-auto px-1.5 py-0 text-[10px] tabular-nums", children: items.length })] }), _jsx("ul", { className: "flex flex-col divide-y divide-border/60", role: "list", children: sorted.map((item) => (_jsxs("li", { className: "flex items-start gap-2 px-2.5 py-2", children: [_jsx(CircleAlert, { "aria-hidden": true, className: cn("mt-0.5 size-3.5 shrink-0", item.severity === "critical"
                                ? "text-destructive"
                                : item.severity === "warning"
                                    ? "text-chart-4"
                                    : "text-chart-2") }), _jsxs("div", { className: "min-w-0 flex-1", children: [_jsxs("div", { className: "flex items-center gap-2", children: [_jsx("span", { className: "truncate text-xs font-semibold text-foreground", children: item.title }), _jsx("span", { className: cn("shrink-0 rounded px-1.5 py-px text-[10px] font-semibold uppercase tracking-wide", severityBadge[item.severity]), children: item.severity })] }), item.description ? (_jsx("p", { className: "mt-0.5 line-clamp-2 text-[11px] text-muted-foreground", children: item.description })) : null, (item.owner !== undefined || item.due !== undefined) && (_jsxs("div", { className: "mt-0.5 flex items-center gap-2 text-[11px] text-muted-foreground", children: [item.owner !== undefined ? _jsx("span", { children: item.owner }) : null, item.owner !== undefined && item.due !== undefined ? (_jsx("span", { "aria-hidden": true, children: "\u00B7" })) : null, item.due !== undefined ? (_jsx("span", { className: "font-medium text-chart-4", children: item.due })) : null] }))] }), onDrilldown ? (_jsx(Button, { variant: "ghost", size: "icon-xs", onClick: () => onDrilldown(item.id), "aria-label": `Open ${item.title}`, className: "shrink-0 text-muted-foreground", children: _jsx(ChevronRight, {}) })) : null] }, item.id))) })] }));
}
//# sourceMappingURL=action-required-queue.js.map