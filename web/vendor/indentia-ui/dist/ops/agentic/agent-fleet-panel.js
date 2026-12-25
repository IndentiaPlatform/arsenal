"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
const chipByTone = {
    teal: "bg-chart-1/15 text-chart-1",
    cyan: "bg-chart-2/15 text-chart-2",
    violet: "bg-chart-3/15 text-chart-3",
    amber: "bg-chart-4/15 text-chart-4",
    slate: "bg-chart-5/15 text-chart-5",
};
const dotByStatus = {
    active: "bg-chart-1",
    working: "bg-chart-4 motion-safe:animate-pulse",
    idle: "bg-muted-foreground/40",
};
/**
 * C016 AgentFleetPanel — compacte lijst van AI-agents met taken/status.
 * Ref screenshots 001/004/005/006 (NSCALE sidebar "AI FLEET · 3 ACTIVE ·
 * 12 TASKS": kaarten met abbr-chip links, naam + "n tasks", statuspunt).
 */
export function AgentFleetPanel({ agents, activeAgentId, onSelect, header, hideHeader = false, className, }) {
    const activeCount = agents.filter((a) => a.status !== "idle").length;
    const taskTotal = agents.reduce((sum, a) => sum + a.taskCount, 0);
    const headerText = header ?? `AI Fleet · ${activeCount} active · ${taskTotal} tasks`;
    return (_jsxs("div", { className: cn("flex flex-col gap-1.5", className), children: [!hideHeader ? (_jsx("div", { className: "px-1 text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: headerText })) : null, _jsx("ul", { className: "flex flex-col gap-1", role: "list", children: agents.map((agent) => {
                    const isActive = agent.id === activeAgentId;
                    return (_jsx("li", { children: _jsxs("button", { type: "button", onClick: onSelect ? () => onSelect(agent) : undefined, "aria-pressed": isActive, className: cn("flex w-full items-center gap-2.5 rounded-md border px-2 py-1.5 text-left transition-colors", isActive
                                ? "border-primary/50 bg-accent"
                                : "border-border bg-card hover:bg-accent/50", !onSelect && "cursor-default"), children: [_jsx("span", { className: cn("flex size-7 shrink-0 items-center justify-center rounded font-mono text-[10px] font-bold uppercase", chipByTone[agent.tone ?? "teal"]), "aria-hidden": true, children: agent.abbr }), _jsxs("span", { className: "min-w-0 flex-1", children: [_jsx("span", { className: "block truncate text-xs font-medium text-foreground", children: agent.name }), _jsxs("span", { className: "block text-[10px] text-muted-foreground", children: [agent.taskCount, " ", agent.taskCount === 1 ? "task" : "tasks"] })] }), _jsx("span", { className: cn("size-1.5 shrink-0 rounded-full", dotByStatus[agent.status]), role: "img", "aria-label": agent.status })] }) }, agent.id));
                }) })] }));
}
//# sourceMappingURL=agent-fleet-panel.js.map