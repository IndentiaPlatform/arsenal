"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
/**
 * C053 CapabilityBlueprintMatrix (v1-minimaal) — dichte capability-matrix met
 * swimlanes vol proceskaarten, één uitgelicht gebied en een integratiestrook
 * onderaan, naar het FPAC business blueprint-wandbeeld (lanes FUND / MANAGE /
 * CONSERVE / RECOVER / CONNECT met uitgelicht "Data Management"-blok;
 * ref screenshot 043).
 */
export function CapabilityBlueprintMatrix({ swimlanes, highlightedLaneId, integrations = [], integrationsTitle = "Integrations", onCardClick, className, }) {
    return (_jsxs("div", { className: cn("flex flex-col gap-2 rounded-md border border-border bg-card p-2", className), children: [_jsx("div", { className: "grid gap-2", style: { gridTemplateColumns: `repeat(${swimlanes.length}, minmax(0, 1fr))` }, children: swimlanes.map((lane) => {
                    const laneHighlighted = lane.id === highlightedLaneId;
                    return (_jsxs("section", { className: cn("flex flex-col gap-1 rounded-sm border border-border bg-background p-1.5", laneHighlighted && "border-ring bg-accent/40 ring-1 ring-ring"), children: [_jsx("h3", { className: "px-0.5 text-[9px] font-semibold uppercase tracking-widest text-muted-foreground", children: lane.title }), _jsx("div", { className: "grid grid-cols-2 gap-1", children: lane.cards.map((card) => (_jsx("button", { type: "button", onClick: () => onCardClick?.(lane.id, card.id), className: cn("truncate rounded-xs border border-border bg-muted/50 px-1 py-0.5 text-left text-[9px] leading-tight text-foreground transition-colors hover:bg-accent/60", card.highlight && "border-primary/50 bg-primary/10 text-primary"), title: card.label, children: card.label }, card.id))) })] }, lane.id));
                }) }), integrations.length > 0 ? (_jsxs("div", { className: "flex items-center gap-1.5 rounded-sm border border-border bg-muted/40 px-2 py-1.5", children: [_jsx("span", { className: "text-[9px] font-semibold uppercase tracking-widest text-muted-foreground", children: integrationsTitle }), _jsx("div", { className: "flex flex-wrap items-center gap-1", children: integrations.map((integration) => (_jsx("span", { className: "rounded-full border border-border bg-background px-1.5 py-0.5 text-[9px] text-foreground", children: integration }, integration))) })] })) : null] }));
}
//# sourceMappingURL=capability-blueprint-matrix.js.map