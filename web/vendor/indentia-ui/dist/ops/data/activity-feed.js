"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
import { Progress } from "../../primitives/progress.js";
const statusDot = {
    running: "bg-chart-2 motion-safe:animate-pulse",
    queued: "bg-muted-foreground/50",
    done: "bg-chart-1",
    error: "bg-destructive",
};
const statusLabel = {
    running: "Running",
    queued: "Queued",
    done: "Done",
    error: "Error",
};
/**
 * C026 ActivityFeed — compacte live activiteit/job-queue met gekleurde
 * status-dots, tijden en optionele progress. Ref 052 (Landmark Vision
 * job-feed), 054 (USDA live activity).
 */
export function ActivityFeed({ items, selectedId, onSelect, title, className }) {
    return (_jsxs("div", { className: cn("flex flex-col gap-1", className), children: [title ? (_jsx("div", { className: "px-1 text-[11px] font-semibold uppercase tracking-wide text-muted-foreground", children: title })) : null, _jsx("ul", { className: "flex flex-col", role: "list", children: items.map((item) => {
                    const selected = item.id === selectedId;
                    const row = (_jsxs(_Fragment, { children: [_jsxs("span", { className: "flex items-center gap-2", children: [_jsx("span", { "aria-hidden": true, className: cn("size-2 shrink-0 rounded-full", statusDot[item.status]) }), _jsx("span", { className: "truncate text-xs font-medium text-foreground", children: item.label }), item.time ? (_jsx("span", { className: "ml-auto shrink-0 text-[11px] tabular-nums text-muted-foreground", children: item.time })) : null] }), _jsx("span", { className: "flex items-center gap-2 pl-4", children: _jsx("span", { className: cn("truncate text-[11px] text-muted-foreground", item.status === "error" && "text-destructive"), children: item.sublabel ?? statusLabel[item.status] }) }), item.progress !== undefined ? (_jsx("span", { className: "block pl-4 pt-1", children: _jsx(Progress, { value: item.progress, "aria-label": `${item.label} progress`, className: "h-1" }) })) : null] }));
                    return (_jsx("li", { className: "border-b border-border/60 last:border-b-0", children: onSelect ? (_jsx("button", { type: "button", onClick: () => onSelect(item.id), "aria-pressed": selected, className: cn("block w-full px-1.5 py-1.5 text-left transition-colors hover:bg-accent/50", selected && "bg-accent"), children: row })) : (_jsx("div", { className: "px-1.5 py-1.5", children: row })) }, item.id));
                }) })] }));
}
//# sourceMappingURL=activity-feed.js.map