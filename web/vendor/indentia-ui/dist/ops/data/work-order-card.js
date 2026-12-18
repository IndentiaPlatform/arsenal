"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { Clock } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { toneSoftClass, toneTextClass } from "./tones.js";
function defaultPriorityTone(priority) {
    if (/^P?[12]$/i.test(priority))
        return "red";
    if (/^P?3$/i.test(priority))
        return "amber";
    return "slate";
}
/**
 * C027 WorkOrderCard — losse taakkaart voor in feeds en dispatch-lijsten:
 * id-chip, klant/asset-regel, prioriteit, tags, timer en status.
 * Ref 010 (Hertz WO-44380), 041/042 (USG "All Work Orders").
 */
export function WorkOrderCard({ id, title, subtitle, description, status, priority, priorityTone, tags, timer, timerTone = "red", selected = false, onClick, className, }) {
    return (_jsxs("button", { type: "button", onClick: onClick, "aria-pressed": selected, className: cn("w-full rounded-md border border-border bg-card p-2 text-left transition-colors hover:bg-accent/50", selected && "bg-accent ring-1 ring-ring", className), children: [_jsxs("div", { className: "flex items-center gap-2", children: [_jsx("span", { className: "rounded bg-muted px-1.5 py-px font-mono text-[10px] text-muted-foreground", children: id }), status ? (_jsx("span", { className: cn("rounded px-1.5 py-px text-[10px] font-semibold uppercase tracking-wide", toneSoftClass[status.tone ?? "teal"]), children: status.label })) : null, timer ? (_jsxs("span", { className: cn("ml-auto inline-flex items-center gap-1 text-[11px] font-semibold tabular-nums", toneTextClass[timerTone]), children: [_jsx(Clock, { className: "size-3" }), timer] })) : null] }), _jsx("div", { className: "mt-1 truncate text-xs font-semibold text-foreground", children: title }), subtitle ? (_jsx("div", { className: "truncate text-[11px] text-muted-foreground", children: subtitle })) : null, description ? (_jsx("p", { className: "mt-1 line-clamp-2 text-[11px] leading-snug text-muted-foreground", children: description })) : null, (priority !== undefined || (tags?.length ?? 0) > 0) && (_jsxs("div", { className: "mt-1.5 flex flex-wrap items-center gap-1", children: [priority !== undefined ? (_jsx("span", { className: cn("rounded px-1.5 py-px text-[10px] font-bold uppercase", toneSoftClass[priorityTone ?? defaultPriorityTone(priority)]), children: priority })) : null, tags?.map((tag) => (_jsx("span", { className: "rounded border border-border bg-muted px-1.5 py-px text-[10px] text-muted-foreground", children: tag }, tag)))] }))] }));
}
//# sourceMappingURL=work-order-card.js.map