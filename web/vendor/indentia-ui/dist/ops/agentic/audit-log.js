import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
const chipByTone = {
    default: "bg-muted text-muted-foreground",
    success: "bg-chart-1/15 text-chart-1",
    warning: "bg-chart-4/15 text-chart-4",
    danger: "bg-destructive/15 text-destructive",
    info: "bg-chart-2/15 text-chart-2",
};
/**
 * C025 AuditLog — chronologische actie-log met timeline-rail en
 * actietype-chips. Ref screenshot 002 (NSCALE: compacte rijen met
 * tijdstip, actor en actie).
 */
export function AuditLog({ entries, title = "Audit log", showCount = true, className, }) {
    return (_jsxs("div", { className: cn("flex flex-col gap-2", className), children: [_jsxs("div", { className: "flex items-baseline gap-2", children: [_jsx("h2", { className: "text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: title }), showCount ? (_jsxs("span", { className: "font-mono text-[10px] text-muted-foreground", children: [entries.length, " ", entries.length === 1 ? "entry" : "entries"] })) : null] }), _jsx("ol", { className: "flex flex-col", role: "list", children: entries.map((entry, i) => (_jsxs("li", { className: "flex gap-2.5", children: [_jsxs("div", { className: "flex flex-col items-center pt-1.5", children: [_jsx("span", { className: "size-1.5 shrink-0 rounded-full bg-muted-foreground/60", "aria-hidden": true }), i < entries.length - 1 ? (_jsx("span", { className: "my-0.5 w-px flex-1 bg-border", "aria-hidden": true })) : null] }), _jsxs("div", { className: cn("flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2 gap-y-0.5", i < entries.length - 1 && "pb-2.5"), children: [_jsx("span", { className: "shrink-0 font-mono text-[10px] text-muted-foreground", children: entry.timestamp }), _jsx("span", { className: "shrink-0 text-xs font-medium text-foreground", children: entry.actor }), _jsx("span", { className: cn("shrink-0 rounded px-1.5 py-px text-[9px] font-semibold uppercase tracking-wide", chipByTone[entry.actionTone ?? "default"]), children: entry.actionType }), _jsx("span", { className: "min-w-0 text-xs text-muted-foreground", children: entry.description })] })] }, entry.id))) })] }));
}
//# sourceMappingURL=audit-log.js.map