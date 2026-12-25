"use client";
import { jsxs as _jsxs, jsx as _jsx } from "react/jsx-runtime";
import * as React from "react";
import { CircleCheck, CircleDashed, Flag } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Badge } from "../../primitives/badge.js";
const statusMeta = {
    approved: { label: "Approved", icon: CircleCheck, badge: "border-primary/30 bg-primary/10 text-primary" },
    proposed: { label: "Proposed", icon: CircleDashed, badge: "border-border bg-muted text-muted-foreground" },
    flagged: { label: "Flagged", icon: Flag, badge: "border-destructive/30 bg-destructive/10 text-destructive" },
};
/**
 * C051 ClauseList — juridische clausulelijst met approved/proposed/flagged
 * statussen en optionele proposed language per clausule, naar de K&E Fund
 * Formation Engine side-letter ("Clauses (10)": LPAC Notice, Excuse Rights,
 * Tax Opinion Requirement, …; "1 selected as proposed language";
 * ref screenshot 038).
 */
export function ClauseList({ clauses, selectedId, onSelect, title, addAction, className, }) {
    const listRef = React.useRef(null);
    // APG listbox: roving tabIndex (geselecteerde optie 0, anders de eerste);
    // pijltjes verplaatsen focus (wrappend), Home/End springen, Enter/Space
    // selecteren via de native button-activatie (onClick).
    const rovingId = selectedId && clauses.some((c) => c.id === selectedId) ? selectedId : clauses[0]?.id;
    const onOptionKeyDown = (event, index) => {
        if (clauses.length === 0)
            return;
        let next;
        switch (event.key) {
            case "ArrowDown":
                next = (index + 1) % clauses.length;
                break;
            case "ArrowUp":
                next = (index - 1 + clauses.length) % clauses.length;
                break;
            case "Home":
                next = 0;
                break;
            case "End":
                next = clauses.length - 1;
                break;
            default:
                return;
        }
        event.preventDefault();
        listRef.current?.querySelectorAll('[role="option"]')[next]?.focus();
    };
    return (_jsxs("div", { className: cn("flex flex-col gap-2", className), children: [title || addAction ? (_jsxs("div", { className: "flex items-center justify-between gap-2", children: [title ? (_jsxs("h3", { className: "text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: [title, " (", clauses.length, ")"] })) : (_jsx("span", {})), addAction] })) : null, _jsx("ul", { className: "flex flex-col gap-1.5", role: "listbox", "aria-label": title ?? "Clauses", ref: listRef, children: clauses.map((clause, index) => {
                    const meta = statusMeta[clause.status];
                    const Icon = meta.icon;
                    const selected = clause.id === selectedId;
                    return (_jsx("li", { role: "presentation", children: _jsxs("button", { type: "button", role: "option", "aria-selected": selected, tabIndex: clause.id === rovingId ? 0 : -1, onClick: () => onSelect?.(clause.id), onKeyDown: (event) => onOptionKeyDown(event, index), className: cn("flex w-full flex-col gap-1 rounded-md border border-border bg-card px-3 py-2 text-left transition-colors hover:bg-accent/50", "outline-none focus-visible:ring-2 focus-visible:ring-ring", selected && "border-ring bg-accent/60 ring-1 ring-ring"), children: [_jsxs("span", { className: "flex items-center justify-between gap-2", children: [_jsxs("span", { className: "flex min-w-0 items-center gap-1.5", children: [_jsx(Icon, { className: cn("size-3.5 shrink-0", clause.status === "approved" && "text-primary", clause.status === "proposed" && "text-muted-foreground", clause.status === "flagged" && "text-destructive"), "aria-hidden": true }), _jsx("span", { className: "truncate text-sm font-medium text-foreground", children: clause.title })] }), _jsx(Badge, { variant: "outline", className: cn("shrink-0 text-[10px]", meta.badge), children: meta.label })] }), clause.summary ? (_jsx("span", { className: "text-xs leading-relaxed text-muted-foreground", children: clause.summary })) : null, clause.language ? (_jsx("span", { className: "mt-0.5 rounded-sm border-l-2 border-primary/50 bg-muted/60 px-2 py-1 text-xs italic leading-relaxed text-foreground", children: clause.language })) : null] }) }, clause.id));
                }) })] }));
}
//# sourceMappingURL=clause-list.js.map