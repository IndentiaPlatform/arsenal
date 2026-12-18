"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { User } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Progress } from "../../primitives/progress.js";
import { toneSoftClass } from "./tones.js";
/**
 * C014 KanbanPipelineBoard — horizontale workflow-stages met genummerde
 * kolomkoppen, tellers, actor-labels en compacte cards met progress.
 * Ref 050/051 (FBA Fleet Flow: 7 stages, producer-cards met EST $ en %).
 */
export function KanbanBoard({ columns, selectedCardId, onCardSelect, className, }) {
    return (_jsx("div", { className: cn("flex gap-2 overflow-x-auto pb-2", className), children: columns.map((column, index) => (_jsxs("section", { "aria-label": column.title, className: "flex w-60 shrink-0 flex-col rounded-md border border-border bg-card", children: [_jsxs("header", { className: "border-b border-border px-2 py-1.5", children: [_jsxs("div", { className: "flex items-baseline gap-1.5", children: [_jsx("span", { className: "font-mono text-[10px] text-muted-foreground", children: String(index + 1).padStart(2, "0") }), _jsx("span", { className: "truncate text-[11px] font-bold uppercase tracking-wide text-foreground", children: column.title }), column.count !== undefined ? (_jsx("span", { className: "ml-auto rounded bg-muted px-1.5 py-px text-[10px] font-semibold tabular-nums text-muted-foreground", children: column.count })) : null] }), column.description ? (_jsx("p", { className: "mt-0.5 line-clamp-2 text-[10px] leading-snug text-muted-foreground", children: column.description })) : null, column.actor !== undefined ? (_jsxs("div", { className: "mt-1 inline-flex items-center gap-1 text-[10px] font-medium text-muted-foreground", children: [_jsx(User, { className: "size-3", "aria-hidden": true }), column.actor] })) : null] }), _jsx("div", { className: "flex flex-col gap-1.5 overflow-y-auto p-1.5", children: column.cards.map((card) => {
                        const selected = card.id === selectedCardId;
                        return (_jsxs("button", { type: "button", onClick: () => onCardSelect?.(card.id), "aria-pressed": selected, className: cn("rounded border border-border bg-background p-1.5 text-left transition-colors hover:bg-accent/50", selected && "bg-accent ring-1 ring-ring"), children: [_jsx("div", { className: "truncate text-[11px] font-semibold text-foreground", children: card.title }), card.subtitle ? (_jsx("div", { className: "truncate text-[10px] text-muted-foreground", children: card.subtitle })) : null, card.tags && card.tags.length > 0 ? (_jsx("div", { className: "mt-1 flex flex-wrap gap-1", children: card.tags.map((tag) => (_jsx("span", { className: cn("rounded px-1 py-px text-[9px] font-semibold uppercase tracking-wide", toneSoftClass[card.tone ?? "slate"]), children: tag }, tag))) })) : null, card.progress !== undefined ? (_jsxs("div", { className: "mt-1.5 flex items-center gap-1.5", children: [_jsx(Progress, { value: card.progress, "aria-label": `${card.title} progress`, className: "h-1" }), _jsxs("span", { className: "shrink-0 text-[9px] tabular-nums text-muted-foreground", children: [Math.round(card.progress), "%"] })] })) : null] }, card.id));
                    }) })] }, column.id))) }));
}
//# sourceMappingURL=kanban-board.js.map