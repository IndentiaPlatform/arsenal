/*
 * Adapted from Spectrum UI, components/spectrumui/recent-activity.tsx
 * https://github.com/arihantcodes/spectrum-ui @ 9962778e309d487952a05f704f0e2d4ed21389d4
 * Apache-2.0; see ../../../LICENSES/spectrum-ui.txt.
 * Changes: semantic tokens, stable IDs, required data, semantic list/time,
 * responsive descriptions; demo defaults and entrance motion removed.
 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { useId } from "react";
import { cn } from "../../lib/utils.js";
export function RecentActivity({ title, items, emptyMessage, className }) {
    const headingId = useId();
    return (_jsx("section", { "aria-labelledby": headingId, "data-slot": "recent-activity", className: cn("min-w-0 rounded-xl border border-border bg-muted/40 p-1.5", className), children: _jsxs("div", { className: "overflow-hidden rounded-lg border border-border bg-card text-card-foreground", children: [_jsx("h2", { id: headingId, className: "border-b border-border px-4 py-3 text-sm font-semibold", children: title }), items.length ? _jsx("ul", { className: "divide-y divide-border", children: items.map((item) => _jsxs("li", { className: "flex items-start gap-3 px-4 py-3", children: [item.icon ? _jsx("span", { "aria-hidden": "true", className: "mt-0.5 shrink-0 text-muted-foreground [&_svg]:size-4", children: item.icon }) : null, _jsxs("div", { className: "min-w-0 flex-1", children: [_jsx("p", { className: "break-words text-sm font-medium", children: item.title }), _jsx("div", { className: "mt-1 text-xs text-muted-foreground", children: item.description }), item.timestamp ? _jsx("time", { dateTime: item.timestamp.dateTime, className: "mt-1 block text-xs text-muted-foreground", children: item.timestamp.label }) : null] })] }, item.id)) }) : _jsx("p", { className: "px-4 py-5 text-sm text-muted-foreground", children: emptyMessage })] }) }));
}
//# sourceMappingURL=recent-activity.js.map