"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { X } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../../primitives/tabs.js";
import { toneSoftClass } from "./tones.js";
/**
 * C032 DetailDrawer — niet-modale rechter detaildrawer (fixed aside) met
 * CLOSE-knop, titel, chips, tabs en footer-acties. Ref 029 (Aircraft
 * Details OVERVIEW/MAINTENANCE), 032/035.
 */
export function DetailDrawer({ open, onClose, title, chips, headerExtra, tabs, defaultTab, footer, width = 400, children, className, }) {
    if (!open)
        return null;
    return (_jsxs("aside", { role: "complementary", "aria-label": title, style: { width }, className: cn("fixed inset-y-0 right-0 z-40 flex max-w-full flex-col border-l border-border bg-background shadow-lg", className), children: [_jsxs("div", { className: "border-b border-border px-3 pb-2 pt-2.5", children: [_jsxs("div", { className: "flex items-center gap-2", children: [_jsxs("button", { type: "button", onClick: onClose, className: "inline-flex items-center gap-1 text-[11px] font-semibold uppercase tracking-wide text-muted-foreground hover:text-foreground", children: [_jsx(X, { className: "size-3.5", "aria-hidden": true }), "Close"] }), headerExtra ? _jsx("div", { className: "ml-auto flex items-center gap-2", children: headerExtra }) : null] }), _jsx("h2", { className: "mt-1.5 text-base font-bold uppercase tracking-wide text-foreground", children: title }), chips && chips.length > 0 ? (_jsx("div", { className: "mt-1 flex flex-wrap items-center gap-1", children: chips.map((chip) => (_jsx("span", { className: cn("rounded px-1.5 py-px text-[10px] font-semibold uppercase tracking-wide", toneSoftClass[chip.tone ?? "slate"]), children: chip.label }, chip.label))) })) : null] }), tabs && tabs.length > 0 ? (_jsxs(Tabs, { defaultValue: defaultTab ?? tabs[0].id, className: "flex min-h-0 flex-1 flex-col gap-0", children: [_jsx(TabsList, { variant: "line", className: "w-full justify-start border-b border-border px-3", children: tabs.map((tab) => (_jsx(TabsTrigger, { value: tab.id, className: "text-[11px] font-semibold uppercase tracking-wide", children: tab.label }, tab.id))) }), tabs.map((tab) => (_jsx(TabsContent, { value: tab.id, className: "min-h-0 flex-1 overflow-y-auto p-3", children: tab.content }, tab.id)))] })) : (_jsx("div", { className: "min-h-0 flex-1 overflow-y-auto p-3", children: children })), footer ? (_jsx("div", { className: "flex items-center justify-end gap-2 border-t border-border px-3 py-2", children: footer })) : null] }));
}
//# sourceMappingURL=detail-drawer.js.map