import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { Zap } from "lucide-react";
import { Skeleton } from "../../primitives/skeleton.js";
import { cn } from "../../lib/utils.js";
function WorkingPill({ label }) {
    return (_jsxs("span", { className: "flex shrink-0 items-center gap-1.5 rounded-full border border-border px-2 py-0.5 text-[10px] text-muted-foreground", role: "status", children: [_jsx("span", { className: "flex items-center gap-0.5", "aria-hidden": true, children: [0, 150, 300].map((delay) => (_jsx("span", { className: "size-1 motion-safe:animate-pulse rounded-full bg-chart-1", style: { animationDelay: `${delay}ms` } }, delay))) }), label] }));
}
/**
 * C017 AgentThinkingPanel — rechterpaneel met agent-redenering: detected
 * event, subtitle-chips en secties. Ref screenshots 006/015/027/029
 * (NSCALE "⚡ AGENT THINKING · BOM Update Detected · Rev 5 → Rev 6 ·
 * Helios-02 · Cluster A", secties "BOM Changes"/"Affected POs").
 */
export function AgentThinkingPanel({ title, chips, sections, loading = false, workingLabel, tag = "Agent thinking", className, }) {
    return (_jsxs("div", { className: cn("flex flex-col gap-4 rounded-md border-l-2 border-primary bg-card p-4", className), children: [_jsxs("div", { className: "flex flex-wrap items-center gap-x-3 gap-y-1.5", children: [_jsxs("span", { className: "flex shrink-0 items-center gap-1 rounded bg-primary/10 px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-widest text-primary", children: [_jsx(Zap, { className: "size-3", "aria-hidden": true }), tag] }), _jsx("span", { className: "text-sm font-semibold text-foreground", children: title }), chips?.map((chip) => (_jsx("span", { className: "rounded border border-border px-1.5 py-0.5 text-[10px] text-muted-foreground", children: chip }, chip))), workingLabel ? (_jsx("span", { className: "ml-auto", children: _jsx(WorkingPill, { label: workingLabel }) })) : null] }), sections?.map((section) => (_jsxs("section", { className: "flex flex-col gap-2", children: [_jsx("h3", { className: "text-xs font-semibold uppercase tracking-wide text-foreground", children: section.title }), loading ? (_jsxs("div", { className: "flex flex-col gap-1.5", "aria-busy": true, children: [_jsx(Skeleton, { className: "h-3 w-full" }), _jsx(Skeleton, { className: "h-3 w-4/5" }), _jsx(Skeleton, { className: "h-3 w-3/5" })] })) : (_jsx("div", { className: "text-xs text-muted-foreground", children: section.content }))] }, section.id)))] }));
}
//# sourceMappingURL=agent-thinking-panel.js.map