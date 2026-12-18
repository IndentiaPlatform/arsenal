"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { Hand, Zap } from "lucide-react";
import { Button } from "../../primitives/button.js";
import { cn } from "../../lib/utils.js";
const borderBySeverity = {
    info: "border-l-chart-2",
    medium: "border-l-chart-4",
    high: "border-l-chart-1",
    critical: "border-l-destructive",
};
/**
 * C048 RecommendationPanel — AI-aanbevelingskaarten met severity-rand en
 * finding → recommendation. Ref screenshots 028 (Broker OS "AI.R TAKEAWAYS":
 * "CONVERSION — HIGH IMPACT" met uppercase finding + aanbeveling) en
 * 036/042 (Security Forge remediation met Manual/Automated-toggle).
 */
export function RecommendationPanel({ items, title, mode, onModeChange, className, }) {
    return (_jsxs("div", { className: cn("flex flex-col gap-3", className), children: [(title || onModeChange) && (_jsxs("div", { className: "flex items-center justify-between gap-2", children: [title ? (_jsx("h2", { className: "text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: title })) : (_jsx("span", {})), onModeChange ? (_jsxs("div", { className: "flex items-center gap-1", role: "group", "aria-label": "Remediation mode", children: [_jsxs(Button, { variant: mode === "manual" ? "secondary" : "ghost", size: "xs", "aria-pressed": mode === "manual", onClick: () => onModeChange("manual"), children: [_jsx(Hand, {}), " Manual"] }), _jsxs(Button, { variant: mode === "automated" ? "secondary" : "ghost", size: "xs", "aria-pressed": mode === "automated", onClick: () => onModeChange("automated"), children: [_jsx(Zap, {}), " Automated"] })] })) : null] })), _jsx("ul", { className: "flex flex-col gap-3", role: "list", children: items.map((item) => (_jsxs("li", { className: cn("flex flex-col gap-1.5 rounded-md border border-border border-l-2 bg-card py-2.5 pl-3 pr-3", borderBySeverity[item.severity]), children: [_jsx("h3", { className: "text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: item.header }), _jsx("p", { className: "text-[11px] font-medium uppercase leading-relaxed tracking-wide text-foreground", children: item.finding }), _jsx("p", { className: "text-xs leading-relaxed text-muted-foreground", children: item.recommendation }), item.evidence?.length ? (_jsx("ul", { className: "mt-0.5 flex flex-col gap-0.5 border-t border-border pt-1.5", children: item.evidence.map((line) => (_jsx("li", { className: "font-mono text-[10px] text-muted-foreground", children: line }, line))) })) : null, item.actions?.length ? (_jsx("div", { className: "mt-1 flex flex-wrap gap-1.5", children: item.actions.map((action) => (_jsx(Button, { variant: action.tone ?? "outline", size: "xs", onClick: action.onAction, children: action.label }, action.label))) })) : null] }, item.id))) })] }));
}
//# sourceMappingURL=recommendation-panel.js.map