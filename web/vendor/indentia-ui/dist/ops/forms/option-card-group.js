"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import * as React from "react";
import { cn } from "../../lib/utils.js";
import { Switch } from "../../primitives/switch.js";
/**
 * C050-deel OptionCardGroup — verticale stapel optiekaarten in de stijl van de
 * Apollo roll-off-strategie (ref screenshot 035: "Apollo defaults to rolling
 * forward" geselecteerd met accent-achtergrond; "Allow Apollo to downgrade" en
 * "Freeze all version changes" als toggle-rijen).
 */
export function OptionCardGroup({ options, selectedId, onSelect, onToggle, className, }) {
    const groupRef = React.useRef(null);
    // APG radio-group: roving tabIndex — de geselecteerde radio krijgt 0,
    // de rest -1; zonder selectie is de eerste (niet-disabled) radio 0.
    const radioIds = options.filter((o) => o.control === "radio" && !o.disabled).map((o) => o.id);
    const rovingId = selectedId && radioIds.includes(selectedId) ? selectedId : radioIds[0];
    const onRadioKeyDown = (event, id) => {
        const index = radioIds.indexOf(id);
        if (index < 0)
            return;
        let next;
        switch (event.key) {
            case "ArrowDown":
            case "ArrowRight":
                next = (index + 1) % radioIds.length;
                break;
            case "ArrowUp":
            case "ArrowLeft":
                next = (index - 1 + radioIds.length) % radioIds.length;
                break;
            case " ":
                event.preventDefault();
                onSelect?.(id);
                return;
            default:
                return;
        }
        event.preventDefault();
        const nextId = radioIds[next];
        if (!nextId)
            return;
        // Pijltjes verplaatsen focus én selecteren (selection follows focus).
        onSelect?.(nextId);
        const radios = Array.from(groupRef.current?.querySelectorAll('[role="radio"]') ?? []).filter((el) => !el.disabled);
        radios[next]?.focus();
    };
    return (_jsx("div", { role: "radiogroup", ref: groupRef, className: cn("flex flex-col gap-2", className), children: options.map((option) => {
            const Icon = option.icon;
            const selected = option.control === "radio" && option.id === selectedId;
            const body = (_jsxs(_Fragment, { children: [Icon ? (_jsx(Icon, { className: cn("mt-0.5 size-4 shrink-0", selected ? "text-primary" : "text-muted-foreground"), "aria-hidden": true })) : null, _jsxs("span", { className: "flex min-w-0 flex-1 flex-col gap-0.5", children: [_jsx("span", { className: "text-sm font-medium text-foreground", children: option.title }), option.description ? (_jsx("span", { className: "text-xs leading-relaxed text-muted-foreground", children: option.description })) : null] })] }));
            if (option.control === "toggle") {
                return (_jsxs("div", { className: cn("flex items-start gap-3 rounded-md border border-border bg-card px-3 py-2.5", option.disabled && "opacity-50"), children: [body, _jsx(Switch, { checked: Boolean(option.enabled), disabled: option.disabled, onCheckedChange: (checked) => onToggle?.(option.id, checked), "aria-label": option.title, className: "mt-0.5" })] }, option.id));
            }
            return (_jsx("button", { type: "button", role: "radio", "aria-checked": selected, disabled: option.disabled, tabIndex: option.id === rovingId ? 0 : -1, onClick: () => onSelect?.(option.id), onKeyDown: (event) => onRadioKeyDown(event, option.id), className: cn("flex items-start gap-3 rounded-md border border-border bg-card px-3 py-2.5 text-left transition-colors", "hover:bg-accent/50 disabled:cursor-not-allowed disabled:opacity-50", "outline-none focus-visible:ring-2 focus-visible:ring-ring", selected && "border-ring bg-accent/60 ring-1 ring-ring"), children: body }, option.id));
        }) }));
}
//# sourceMappingURL=option-card-group.js.map