"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import * as React from "react";
import { Bot, MoveRight, ZoomIn, ZoomOut } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Badge } from "../../primitives/badge.js";
import { Button } from "../../primitives/button.js";
const kindMeta = {
    source: { label: "Source", chip: "border-chart-2/40 bg-chart-2/10 text-foreground" },
    agent: { label: "Agent", chip: "border-primary/40 bg-primary/10 text-primary" },
    gate: { label: "Gate", chip: "border-chart-4/40 bg-chart-4/10 text-foreground" },
    output: { label: "Output", chip: "border-border bg-muted text-muted-foreground" },
};
const MIN_ZOOM = 0.5;
const MAX_ZOOM = 1.5;
/**
 * C047 PipelineDiagram — horizontaal stagediagram met pijlconnectoren,
 * genummerde stagekaarten met agents, selectie en zoomknoppen (CSS-scale),
 * naar de Security Forge pipeline-detail "Containerized Application Security
 * Review": Attack Surface → Container Escape → Triage (PARALLEL, 3 agents) →
 * Report → + Add Stage (ref screenshot 031).
 */
export function PipelineDiagram({ stages, selectedStageId, onSelect, addStageSlot, initialZoom = 1, className, }) {
    const [zoom, setZoom] = React.useState(initialZoom);
    return (_jsxs("div", { className: cn("relative overflow-hidden rounded-md border border-border bg-card", className), children: [_jsx("div", { className: "overflow-auto px-4 py-5", children: _jsxs("div", { className: "flex w-max items-start gap-3", style: { transform: `scale(${zoom})`, transformOrigin: "top left" }, children: [stages.map((stage, index) => {
                            const meta = kindMeta[stage.kind];
                            const selected = stage.id === selectedStageId;
                            return (_jsxs(React.Fragment, { children: [index > 0 ? (_jsx(MoveRight, { className: "mt-8 size-5 shrink-0 text-muted-foreground", "aria-hidden": true })) : null, _jsxs("button", { type: "button", onClick: () => onSelect?.(stage.id), className: cn("flex w-48 flex-col gap-1.5 rounded-md border border-border bg-background px-3 py-2.5 text-left transition-colors hover:bg-accent/40", selected && "border-ring bg-accent/60 ring-1 ring-ring"), children: [_jsxs("span", { className: "flex items-center justify-between gap-2", children: [_jsxs("span", { className: "flex min-w-0 items-center gap-1.5", children: [_jsx("span", { className: "flex size-4.5 shrink-0 items-center justify-center rounded-sm bg-primary font-mono text-[10px] font-semibold text-primary-foreground", children: index + 1 }), _jsx("span", { className: "truncate text-xs font-semibold text-foreground", children: stage.title })] }), _jsx(Badge, { variant: "outline", className: cn("shrink-0 rounded-sm text-[9px] uppercase", meta.chip), children: meta.label })] }), stage.description ? (_jsx("span", { className: "text-[10px] uppercase tracking-wide text-muted-foreground", children: stage.description })) : null, stage.agents?.length ? (_jsx("span", { className: "flex flex-col gap-1", children: stage.agents.map((agent) => (_jsxs("span", { className: "flex items-center gap-1.5 rounded-sm border border-border bg-muted/50 px-1.5 py-1 text-[10px] text-foreground", children: [_jsx(Bot, { className: "size-2.5 shrink-0 text-muted-foreground", "aria-hidden": true }), _jsx("span", { className: "truncate", children: agent.name })] }, agent.name))) })) : null] })] }, stage.id));
                        }), addStageSlot ? (_jsxs(_Fragment, { children: [_jsx(MoveRight, { className: "mt-8 size-5 shrink-0 text-muted-foreground", "aria-hidden": true }), _jsx("div", { className: "flex h-20 w-36 items-center justify-center rounded-md border border-dashed border-border", children: addStageSlot })] })) : null] }) }), _jsxs("div", { className: "absolute right-2 bottom-2 flex flex-col gap-1 rounded-md border border-border bg-background p-0.5", children: [_jsx(Button, { size: "icon-xs", variant: "ghost", "aria-label": "Zoom in", onClick: () => setZoom((z) => Math.min(MAX_ZOOM, Math.round((z + 0.1) * 10) / 10)), children: _jsx(ZoomIn, { "aria-hidden": true }) }), _jsx(Button, { size: "icon-xs", variant: "ghost", "aria-label": "Zoom out", onClick: () => setZoom((z) => Math.max(MIN_ZOOM, Math.round((z - 0.1) * 10) / 10)), children: _jsx(ZoomOut, { "aria-hidden": true }) })] })] }));
}
//# sourceMappingURL=pipeline-diagram.js.map