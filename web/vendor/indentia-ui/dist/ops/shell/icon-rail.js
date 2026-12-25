/** C002 IconRail — smalle (w-12) verticale icon-only navigatie met tooltips en badges — ref 004/011/026/030/037 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger, } from "../../primitives/tooltip.js";
function RailButton({ item, active, onSelect, }) {
    return (_jsxs(Tooltip, { children: [_jsx(TooltipTrigger, { asChild: true, children: _jsxs("button", { type: "button", "aria-label": item.label, "aria-current": active ? "page" : undefined, onClick: onSelect ? () => onSelect(item.id) : undefined, className: cn("relative flex size-9 shrink-0 items-center justify-center rounded-md outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring [&>svg]:size-4", active
                        ? "bg-sidebar-accent text-sidebar-primary"
                        : "text-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground"), children: [item.icon, item.badge !== undefined ? (_jsx("span", { className: "absolute -top-0.5 -right-0.5 flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-primary px-0.5 text-[8px] font-bold tabular-nums text-primary-foreground", children: item.badge })) : null] }) }), _jsx(TooltipContent, { side: "right", children: item.label })] }));
}
export function IconRail({ items, activeId, onSelect, bottomItems, footer, className, }) {
    return (_jsx(TooltipProvider, { delayDuration: 300, children: _jsxs("nav", { "data-slot": "icon-rail", "aria-label": "Modulenavigatie", className: cn("flex w-12 min-h-0 flex-col items-center gap-1 overflow-y-auto border-r border-border bg-sidebar py-2", className), children: [items.map((item) => (_jsx(RailButton, { item: item, active: item.id === activeId, onSelect: onSelect }, item.id))), bottomItems?.length || footer ? (_jsxs("div", { className: "mt-auto flex flex-col items-center gap-1 pt-2", children: [bottomItems?.map((item) => (_jsx(RailButton, { item: item, active: item.id === activeId, onSelect: onSelect }, item.id))), footer] })) : null] }) }));
}
//# sourceMappingURL=icon-rail.js.map