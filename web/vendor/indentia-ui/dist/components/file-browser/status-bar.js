/**
 * StatusBar — statusbalk onderaan de Verkenner: aantallen items/selectie,
 * klembordstatus, achtergrond-verversing en mutatiefouten.
 */
"use client";
import { jsxs as _jsxs, jsx as _jsx } from "react/jsx-runtime";
import { Clipboard, Loader2, Scissors } from "lucide-react";
import { formatLabel } from "./types.js";
import { formatBytes } from "./file-rows.js";
export function StatusBar({ controller: c, labels: t }) {
    const nodes = c.listing.nodes;
    const selected = nodes.filter((n) => c.selectedIds.has(n.id));
    const selectedBytes = selected.reduce((sum, n) => sum + (n.kind === "file" ? (n.size ?? 0) : 0), 0);
    return (_jsxs("div", { className: "flex items-center justify-between gap-3 border-t border-border bg-background px-2.5 py-1 text-[11px] text-muted-foreground", children: [_jsxs("div", { className: "flex min-w-0 items-center gap-2", children: [_jsxs("span", { className: "shrink-0", children: [formatLabel(t.itemsCount, { count: nodes.length }), c.listing.nextToken ? "+" : ""] }), selected.length > 0 ? (_jsxs("span", { className: "shrink-0", children: ["\u00B7 ", formatLabel(t.selectedCount, { count: selected.length }), selectedBytes > 0 ? ` (${formatBytes(selectedBytes)})` : ""] })) : null, c.mutationError ? (_jsxs("span", { className: "truncate text-destructive", role: "alert", children: ["\u00B7 ", c.mutationError] })) : null] }), _jsxs("div", { className: "flex shrink-0 items-center gap-3", children: [c.clipboard ? (_jsxs("span", { className: "flex items-center gap-1", children: [c.clipboard.operation === "cut" ? (_jsx(Scissors, { className: "size-3", "aria-hidden": true })) : (_jsx(Clipboard, { className: "size-3", "aria-hidden": true })), formatLabel(c.clipboard.operation === "cut" ? t.clipboardCut : t.clipboardCopy, { count: c.clipboard.nodes.length })] })) : null, c.listing.refreshing ? (_jsxs("span", { className: "flex items-center gap-1", role: "status", children: [_jsx(Loader2, { className: "size-3 animate-spin", "aria-hidden": true }), t.refreshing] })) : null, c.currentAdapter ? (_jsx("span", { className: "hidden truncate sm:inline", children: c.currentAdapter.label })) : null] })] }));
}
//# sourceMappingURL=status-bar.js.map