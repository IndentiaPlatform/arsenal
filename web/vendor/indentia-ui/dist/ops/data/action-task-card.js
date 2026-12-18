"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import { Circle, CircleCheck } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Progress } from "../../primitives/progress.js";
import { toneSoftClass } from "./tones.js";
/**
 * C015 ActionTaskCard — uitvoerkaart voor een actie/taak/subproces met
 * voortgang, checklist, statusbadge en target-system-chip. Ref 002
 * (ShipOS AIP workflow processor taken), 050 (FBA stage-kaart).
 */
export function ActionTaskCard({ title, subtitle, progress, checklist, status, targetSystem, onClick, className, }) {
    const body = (_jsxs(_Fragment, { children: [_jsxs("div", { className: "flex items-center gap-2", children: [_jsx("span", { className: "truncate text-xs font-semibold text-foreground", children: title }), status ? (_jsx("span", { className: cn("shrink-0 rounded px-1.5 py-px text-[10px] font-semibold uppercase tracking-wide", toneSoftClass[status.tone ?? "cyan"]), children: status.label })) : null, targetSystem !== undefined ? (_jsx("span", { className: "ml-auto shrink-0 rounded border border-border bg-muted px-1.5 py-px font-mono text-[10px] text-muted-foreground", children: targetSystem })) : null] }), subtitle ? (_jsx("div", { className: "mt-0.5 truncate text-[11px] text-muted-foreground", children: subtitle })) : null, progress !== undefined ? (_jsxs("div", { className: "mt-1.5 flex items-center gap-2", children: [_jsx(Progress, { value: progress, "aria-label": `${title} progress`, className: "h-1.5" }), _jsxs("span", { className: "shrink-0 text-[10px] font-semibold tabular-nums text-muted-foreground", children: [Math.round(progress), "%"] })] })) : null, checklist && checklist.length > 0 ? (_jsx("ul", { className: "mt-1.5 flex flex-col gap-0.5", role: "list", children: checklist.map((item) => (_jsxs("li", { className: "flex items-center gap-1.5 text-[11px]", children: [item.done ? (_jsx(CircleCheck, { className: "size-3.5 shrink-0 text-chart-1", "aria-hidden": true })) : (_jsx(Circle, { className: "size-3.5 shrink-0 text-muted-foreground/50", "aria-hidden": true })), _jsx("span", { className: cn(item.done ? "text-muted-foreground line-through" : "text-foreground"), children: item.label })] }, item.label))) })) : null] }));
    if (onClick) {
        return (_jsx("button", { type: "button", onClick: onClick, className: cn("w-full rounded-md border border-border bg-card p-2 text-left transition-colors hover:bg-accent/50", className), children: body }));
    }
    return _jsx("div", { className: cn("rounded-md border border-border bg-card p-2", className), children: body });
}
//# sourceMappingURL=action-task-card.js.map