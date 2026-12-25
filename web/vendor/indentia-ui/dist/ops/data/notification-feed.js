"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { AlertTriangle, Check, Clock, RotateCcw, Sparkles, X } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Badge } from "../../primitives/badge.js";
import { Button } from "../../primitives/button.js";
function KindIcon({ kind }) {
    switch (kind) {
        case "pending":
            return _jsx(Clock, { className: "size-4 text-chart-4", "aria-hidden": true });
        case "accepted":
            return _jsx(Check, { className: "size-4 text-chart-1", "aria-hidden": true });
        case "auto_accepted":
            return _jsx(Sparkles, { className: "size-4 text-chart-1", "aria-hidden": true });
        case "rejected":
            return _jsx(X, { className: "size-4 text-destructive", "aria-hidden": true });
        case "reverted":
            return _jsx(RotateCcw, { className: "size-4 text-muted-foreground", "aria-hidden": true });
    }
}
function Meta({ item, highRiskLabel, conflictLabel, }) {
    return (_jsxs("p", { className: "mt-0.5 flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground", children: [_jsx("span", { children: item.statusLabel }), item.factClass ? (_jsx(Badge, { variant: "secondary", className: "px-1.5 py-0 font-mono text-[10px]", children: item.factClass })) : null, item.highRisk ? (_jsx("span", { className: "rounded bg-chart-4/15 px-1.5 py-0.5 text-[10px] font-medium text-chart-4", children: highRiskLabel })) : null, item.conflict ? (_jsxs("span", { className: "inline-flex items-center gap-1 rounded bg-destructive/15 px-1.5 py-0.5 text-[10px] font-medium text-destructive", children: [_jsx(AlertTriangle, { className: "size-3" }), " ", conflictLabel] })) : null, item.time ? _jsxs("span", { children: ["\u00B7 ", item.time] }) : null] }));
}
/**
 * NotificationFeed — presentational personal-KG notification list. Renders both
 * the header popup (`compact`: whole row opens detail, no buttons) and the full
 * screen (title opens detail, inline Accept/Reject). App-agnostic: the consumer
 * supplies items, opens/decisions via callbacks, and all labels.
 */
export function NotificationFeed({ items, onOpen, onAccept, onReject, compact = false, busy = false, busyId, acceptLabel = "Accept", rejectLabel = "Reject", highRiskLabel = "always human", conflictLabel = "conflict", emptyText = "No notifications.", className, }) {
    if (items.length === 0) {
        return (_jsx("p", { className: cn("px-3 py-8 text-center text-sm text-muted-foreground", className), children: emptyText }));
    }
    return (_jsx("ul", { className: cn("divide-y divide-border", className), role: "list", children: items.map((item) => (_jsx("li", { children: compact ? (_jsxs("button", { type: "button", onClick: () => onOpen?.(item.id), className: cn("flex w-full gap-3 px-3 py-2.5 text-left transition-colors hover:bg-muted/50", item.conflict && "border-l-2 border-destructive bg-destructive/5"), children: [_jsx("span", { className: "mt-0.5 shrink-0", children: _jsx(KindIcon, { kind: item.kind }) }), _jsxs("span", { className: "min-w-0 flex-1", children: [_jsx("span", { className: "block truncate text-sm font-medium text-foreground", title: item.title, children: item.title }), _jsx(Meta, { item: item, highRiskLabel: highRiskLabel, conflictLabel: conflictLabel })] })] })) : (_jsxs("div", { className: cn("flex gap-3 px-3 py-2.5 transition-colors hover:bg-muted/50", item.conflict && "border-l-2 border-destructive bg-destructive/5"), children: [_jsx("div", { className: "mt-0.5 shrink-0", children: _jsx(KindIcon, { kind: item.kind }) }), _jsxs("div", { className: "min-w-0 flex-1", children: [_jsx("button", { type: "button", onClick: () => onOpen?.(item.id), className: "block max-w-full truncate text-left text-sm font-medium text-foreground hover:underline", title: item.title, children: item.title }), _jsx(Meta, { item: item, highRiskLabel: highRiskLabel, conflictLabel: conflictLabel }), item.actionable ? (_jsxs("div", { className: "mt-2 flex gap-2", children: [_jsxs(Button, { size: "sm", variant: "default", disabled: busyId ? busyId === item.id : busy, onClick: () => onAccept?.(item.id), children: [_jsx(Check, { className: "size-3.5" }), " ", acceptLabel] }), _jsxs(Button, { size: "sm", variant: "outline", disabled: busyId ? busyId === item.id : busy, onClick: () => onReject?.(item.id), children: [_jsx(X, { className: "size-3.5" }), " ", rejectLabel] })] })) : null] })] })) }, `${item.kind}:${item.id}`))) }));
}
//# sourceMappingURL=notification-feed.js.map