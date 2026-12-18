/** C006 CommandSearch — "Search with Sam"-stijl assistant-zoekbalk met ⌘K cmdk-dialog en filter-chips — ref 026/027/028/029 */
"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import * as React from "react";
import { X } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { CommandDialog, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList, CommandShortcut, } from "../../primitives/command.js";
import { Kbd } from "../../primitives/kbd.js";
export function CommandSearch({ assistantName = "Sam", placeholder, chips, onChipRemove, groups, onSelect, className, }) {
    const [open, setOpen] = React.useState(false);
    const resolvedPlaceholder = placeholder ?? `Search with ${assistantName}`;
    const initials = assistantName.slice(0, 3).toUpperCase();
    React.useEffect(() => {
        const down = (event) => {
            if (event.key === "k" && (event.metaKey || event.ctrlKey)) {
                event.preventDefault();
                setOpen((prev) => !prev);
            }
        };
        document.addEventListener("keydown", down);
        return () => document.removeEventListener("keydown", down);
    }, []);
    return (_jsxs(_Fragment, { children: [_jsxs("div", { "data-slot": "command-search", className: cn("flex h-9 w-full max-w-md items-center gap-2 rounded-md border border-border bg-card px-2", className), children: [_jsx("span", { "aria-hidden": "true", className: "flex size-6 shrink-0 items-center justify-center rounded-full bg-primary/15 text-[8px] font-bold tracking-wide text-primary", children: initials }), _jsx("button", { type: "button", onClick: () => setOpen(true), "aria-label": resolvedPlaceholder, "aria-haspopup": "dialog", className: "flex h-full min-w-0 flex-1 items-center text-left text-sm text-muted-foreground outline-none focus-visible:text-foreground", children: _jsx("span", { className: "truncate", children: resolvedPlaceholder }) }), chips?.map((chip) => (_jsxs("span", { className: "flex shrink-0 items-center gap-1 rounded-sm bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground", children: [chip.label, onChipRemove ? (_jsx("button", { type: "button", "aria-label": `Remove filter ${chip.label}`, onClick: () => onChipRemove(chip.id), className: "flex items-center justify-center rounded-sm outline-none hover:text-foreground focus-visible:ring-1 focus-visible:ring-ring", children: _jsx(X, { className: "size-2.5" }) })) : null] }, chip.id))), _jsx(Kbd, { className: "shrink-0", children: "\u2318K" })] }), _jsxs(CommandDialog, { open: open, onOpenChange: setOpen, title: resolvedPlaceholder, description: "Search across objects, modules and actions", children: [_jsx(CommandInput, { placeholder: resolvedPlaceholder }), _jsxs(CommandList, { children: [_jsx(CommandEmpty, { children: "No results found." }), groups.map((group) => (_jsx(CommandGroup, { heading: group.heading, children: group.items.map((item) => (_jsxs(CommandItem, { value: `${group.heading} ${item.label}`, onSelect: () => {
                                        onSelect?.(item);
                                        setOpen(false);
                                    }, children: [item.icon, _jsx("span", { className: "truncate", children: item.label }), item.hint ? _jsx(CommandShortcut, { children: item.hint }) : null] }, item.id))) }, group.id ?? group.heading)))] })] })] }));
}
//# sourceMappingURL=command-search.js.map