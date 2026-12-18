/** C011 AlertBanner — prominente operationele alert met source-tag en CTA — ref 005/022/023/024 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { ChevronRight, X } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Button } from "../../primitives/button.js";
import { StatusBadge } from "./status-badge.js";
const severityClasses = {
    info: "border-l-chart-2 bg-chart-2/10",
    warning: "border-l-chart-4 bg-chart-4/10",
    critical: "border-l-destructive bg-destructive/10",
    success: "border-l-chart-1 bg-chart-1/10",
};
const ctaClasses = {
    info: "border-chart-2/50 text-chart-2 hover:bg-chart-2/15",
    warning: "border-chart-4/50 text-chart-4 hover:bg-chart-4/15",
    critical: "border-destructive/50 text-destructive hover:bg-destructive/15",
    success: "border-chart-1/50 text-chart-1 hover:bg-chart-1/15",
};
export function AlertBanner({ severity = "warning", source, message, details, cta, onDismiss, icon, className, }) {
    return (_jsxs("div", { role: "alert", "data-slot": "alert-banner", "data-severity": severity, className: cn("flex items-center gap-3 rounded-md border border-border border-l-4 px-3 py-2", severityClasses[severity], className), children: [icon ? (_jsx("span", { className: "shrink-0 text-foreground [&>svg]:size-4", "aria-hidden": "true", children: icon })) : null, source ? (_jsx(StatusBadge, { size: "sm", variant: severity, children: source })) : null, _jsxs("div", { className: "flex min-w-0 flex-1 flex-col gap-0.5", children: [_jsx("span", { className: "truncate text-sm font-medium text-foreground", children: message }), details ? (_jsx("span", { className: "truncate text-xs text-muted-foreground", children: details })) : null] }), cta ? (_jsxs(Button, { variant: "outline", size: "sm", onClick: cta.onClick, className: cn("h-7 shrink-0 gap-1 bg-transparent px-2.5 text-[11px] font-semibold tracking-wide uppercase", ctaClasses[severity]), children: [cta.label, _jsx(ChevronRight, { className: "size-3.5" })] })) : null, onDismiss ? (_jsx(Button, { variant: "ghost", size: "icon", onClick: onDismiss, "aria-label": "Dismiss alert", className: "size-6 shrink-0 text-muted-foreground", children: _jsx(X, { className: "size-3.5" }) })) : null] }));
}
//# sourceMappingURL=alert-banner.js.map