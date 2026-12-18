"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
import { toneBorderLClass, toneSoftClass } from "./tones.js";
const severityBorder = {
    info: toneBorderLClass.cyan,
    success: toneBorderLClass.teal,
    warning: toneBorderLClass.amber,
    critical: toneBorderLClass.red,
};
/**
 * C024 CardFeed — verticale event/work-order-feed met categorie-iconen,
 * severity-accentrand, identifier-chips, timers en urgent-ribbon.
 * Ref 010/011/012/018 (Hertz Fleet-Wide Events), 041 (USG work orders).
 */
export function CardFeed({ items, selectedId, onSelect, title, className }) {
    return (_jsxs("div", { className: cn("flex flex-col gap-1.5", className), children: [title ? (_jsx("div", { className: "px-1 text-[11px] font-semibold uppercase tracking-wide text-muted-foreground", children: title })) : null, _jsx("ul", { className: "flex flex-col gap-1.5", role: "list", children: items.map((item) => {
                    const selected = item.id === selectedId;
                    return (_jsx("li", { children: _jsxs("button", { type: "button", onClick: () => onSelect?.(item.id), "aria-pressed": selected, className: cn("w-full rounded-md border border-border border-l-2 bg-card text-left transition-colors hover:bg-accent/50", severityBorder[item.severity ?? "info"], selected && "bg-accent ring-1 ring-ring"), children: [item.urgentLabel ? (_jsx("div", { className: "rounded-t-md bg-destructive/20 px-2 py-0.5 text-[10px] font-bold uppercase tracking-wider text-destructive", children: item.urgentLabel })) : null, _jsxs("div", { className: "flex items-start gap-2 p-2", children: [item.icon ? (_jsx("span", { "aria-hidden": true, className: cn("mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-md [&>svg]:size-4", toneSoftClass[item.iconTone ?? "slate"]), children: item.icon })) : null, _jsxs("div", { className: "min-w-0 flex-1", children: [_jsxs("div", { className: "flex items-baseline gap-2", children: [_jsx("span", { className: "truncate text-xs font-semibold text-foreground", children: item.title }), item.badges?.map((b) => (_jsx("span", { className: cn("shrink-0 rounded px-1.5 py-px text-[10px] font-semibold uppercase tracking-wide", toneSoftClass[b.tone ?? "slate"]), children: b.label }, b.label))), item.timestamp ? (_jsx("span", { className: "ml-auto shrink-0 text-[11px] tabular-nums text-muted-foreground", children: item.timestamp })) : null] }), item.status ? (_jsx("div", { className: "truncate text-[11px] text-muted-foreground", children: item.status })) : null, item.description ? (_jsx("div", { className: "mt-0.5 line-clamp-2 text-[11px] text-muted-foreground", children: item.description })) : null, item.tags && item.tags.length > 0 ? (_jsx("div", { className: "mt-1 flex flex-wrap items-center gap-1", children: item.tags.map((tag) => (_jsxs("span", { className: cn("inline-flex items-center gap-1 rounded bg-muted px-1.5 py-px text-[10px] text-muted-foreground [&>svg]:size-3", tag.mono !== false && "font-mono", tag.tone && toneSoftClass[tag.tone]), children: [tag.icon, tag.label] }, tag.label))) })) : null] })] })] }) }, item.id));
                }) })] }));
}
//# sourceMappingURL=card-feed.js.map