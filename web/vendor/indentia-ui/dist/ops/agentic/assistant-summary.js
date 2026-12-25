"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { RotateCw } from "lucide-react";
import { Button } from "../../primitives/button.js";
import { cn } from "../../lib/utils.js";
/**
 * C019 AssistantSummary — gegenereerde samenvatting in een dashboard.
 * Ref screenshots 028/029 (Broker OS: "AI.R"-avatar, lopende tekst
 * "The most impactful finding is tha…", "Generated 6/1/2026" + refresh).
 */
export function AssistantSummary({ assistantName, text, generating = false, generatedAt, onRefresh, confidence, className, }) {
    return (_jsxs("div", { className: cn("flex items-start gap-3", className), children: [_jsx("span", { className: "flex size-8 shrink-0 items-center justify-center rounded-full border border-chart-1/50 bg-chart-1/10 text-[9px] font-bold uppercase tracking-tight text-chart-1", "aria-hidden": true, children: assistantName }), _jsxs("div", { className: "flex min-w-0 flex-1 flex-col gap-1.5", children: [_jsxs("p", { className: "text-sm text-foreground", "aria-busy": generating || undefined, children: [text, generating ? (_jsx("span", { className: "ml-0.5 inline-block h-3.5 w-1.5 motion-safe:animate-pulse rounded-[1px] bg-foreground/70 align-middle", "aria-hidden": true })) : null] }), !generating ? (_jsxs("div", { className: "flex items-center gap-2 text-xs text-muted-foreground", children: [generatedAt ? _jsxs("span", { children: ["Generated ", generatedAt] }) : null, onRefresh ? (_jsx(Button, { variant: "ghost", size: "icon-xs", onClick: onRefresh, "aria-label": "Regenerate summary", children: _jsx(RotateCw, {}) })) : null, typeof confidence === "number" ? (_jsxs("span", { className: "rounded border border-border px-1.5 py-0.5 font-mono text-[10px] uppercase tracking-wide", children: ["Conf ", confidence, "%"] })) : null] })) : null] })] }));
}
//# sourceMappingURL=assistant-summary.js.map