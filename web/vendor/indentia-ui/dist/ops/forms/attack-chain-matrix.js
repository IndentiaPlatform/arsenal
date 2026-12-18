"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import * as React from "react";
import { cn } from "../../lib/utils.js";
import { Badge } from "../../primitives/badge.js";
const severityBadge = {
    critical: "border-destructive/40 bg-destructive/10 text-destructive",
    high: "border-destructive/30 bg-destructive/5 text-destructive",
    medium: "border-chart-4/40 bg-chart-4/10 text-foreground",
    low: "border-border bg-muted text-muted-foreground",
};
/** Ids die direct via een link aan `id` grenzen (beide richtingen). */
function connectedIds(id, links) {
    const set = new Set();
    if (!id)
        return set;
    for (const link of links) {
        if (link.fromCardId === id)
            set.add(link.toCardId);
        if (link.toCardId === id)
            set.add(link.fromCardId);
    }
    return set;
}
/**
 * C042 AttackChainMatrix — 4-koloms security-intelligence matrix
 * (Weakness CWE → Attack Pattern CAPEC → Technique MITRE → Defense) met
 * SVG-lijnen tussen gerelateerde kaarten in aangrenzende kolommen en
 * selectie-highlight, naar de Security Forge "Intelligence"-tab: CWE-22/798/321
 * → CAPEC-114/126/191 → T1552.001/T1190/T1078.004 → LocalFilePermissions/
 * DecoyFile/FileAnalysis (ref screenshots 032/033).
 */
export function AttackChainMatrix({ columns, links, selectedCardId, onSelect, className, }) {
    const containerRef = React.useRef(null);
    const cardRefs = React.useRef(new Map());
    const [edges, setEdges] = React.useState([]);
    const measure = React.useCallback(() => {
        const container = containerRef.current;
        if (!container)
            return;
        const base = container.getBoundingClientRect();
        const next = [];
        for (const link of links) {
            const from = cardRefs.current.get(link.fromCardId)?.getBoundingClientRect();
            const to = cardRefs.current.get(link.toCardId)?.getBoundingClientRect();
            if (!from || !to)
                continue;
            next.push({
                from: link.fromCardId,
                to: link.toCardId,
                x1: from.right - base.left,
                y1: from.top + from.height / 2 - base.top,
                x2: to.left - base.left,
                y2: to.top + to.height / 2 - base.top,
            });
        }
        setEdges(next);
    }, [links]);
    React.useLayoutEffect(() => {
        measure();
        const container = containerRef.current;
        if (!container || typeof ResizeObserver === "undefined")
            return;
        const observer = new ResizeObserver(measure);
        observer.observe(container);
        return () => observer.disconnect();
    }, [measure]);
    const neighbours = React.useMemo(() => connectedIds(selectedCardId, links), [selectedCardId, links]);
    const isEmphasized = (id) => selectedCardId !== undefined && (id === selectedCardId || neighbours.has(id));
    return (_jsxs("div", { ref: containerRef, className: cn("relative rounded-md border border-border bg-card p-4", className), children: [_jsx("svg", { className: "pointer-events-none absolute inset-0 size-full", "aria-hidden": true, children: edges.map((edge) => {
                    const active = selectedCardId !== undefined &&
                        (edge.from === selectedCardId || edge.to === selectedCardId);
                    const midX = (edge.x1 + edge.x2) / 2;
                    return (_jsx("path", { d: `M ${edge.x1} ${edge.y1} C ${midX} ${edge.y1}, ${midX} ${edge.y2}, ${edge.x2} ${edge.y2}`, fill: "none", strokeDasharray: active ? undefined : "4 3", className: cn("stroke-border stroke-1", active && "stroke-ring stroke-2", selectedCardId !== undefined && !active && "opacity-40") }, `${edge.from}-${edge.to}`));
                }) }), _jsx("div", { className: "relative grid gap-6", style: { gridTemplateColumns: `repeat(${columns.length}, minmax(0, 1fr))` }, children: columns.map((column) => (_jsxs("div", { className: "flex flex-col gap-2", children: [_jsx("h3", { className: "text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: column.title }), column.cards.map((card) => {
                            const selected = card.id === selectedCardId;
                            const emphasized = isEmphasized(card.id);
                            return (_jsxs("button", { ref: (node) => {
                                    if (node)
                                        cardRefs.current.set(card.id, node);
                                    else
                                        cardRefs.current.delete(card.id);
                                }, type: "button", onClick: () => onSelect?.(card.id), className: cn("flex flex-col gap-1 rounded-md border border-border bg-background px-2.5 py-2 text-left transition-colors hover:bg-accent/40", selected && "border-ring bg-accent/60 ring-1 ring-ring", !selected && emphasized && "border-ring/60", selectedCardId !== undefined && !emphasized && "opacity-50"), children: [_jsxs("span", { className: "flex items-center justify-between gap-1.5", children: [_jsx("span", { className: "font-mono text-[10px] font-semibold text-foreground", children: card.code }), _jsxs("span", { className: "flex items-center gap-1", children: [card.confidence !== undefined ? (_jsxs("span", { className: "font-mono text-[9px] text-muted-foreground", children: [Math.round(card.confidence * 100), "%"] })) : null, card.severity ? (_jsx(Badge, { variant: "outline", className: cn("rounded-sm px-1 text-[9px] uppercase", severityBadge[card.severity]), children: card.severity })) : null] })] }), _jsx("span", { className: "line-clamp-2 text-xs leading-snug text-muted-foreground", children: card.title })] }, card.id));
                        })] }, column.id))) })] }));
}
//# sourceMappingURL=attack-chain-matrix.js.map