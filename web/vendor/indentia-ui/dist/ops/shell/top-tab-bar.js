/** C004 TopTabBar — horizontale module/detail-tabs met badges; compact-uppercase variant (Broker OS) — ref 021/026/028/035/040 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
import { Tabs, TabsList, TabsTrigger } from "../../primitives/tabs.js";
export function TopTabBar({ tabs, activeTab, onTabChange, variant = "default", className, }) {
    const compact = variant === "compact-uppercase";
    return (_jsx(Tabs, { value: activeTab, onValueChange: onTabChange, "data-slot": "top-tab-bar", className: cn("w-full", className), children: _jsx(TabsList, { variant: "line", className: cn("w-full justify-start border-b border-border", compact && "h-8 gap-0"), children: tabs.map((tab) => (_jsxs(TabsTrigger, { value: tab.id, disabled: tab.disabled, className: cn("flex-none", compact &&
                    "px-2.5 text-[11px] font-semibold tracking-wider uppercase"), children: [tab.label, tab.badge !== undefined ? (_jsx("span", { className: "flex h-4 min-w-4 items-center justify-center rounded-full bg-muted px-1 text-[9px] font-semibold tabular-nums text-muted-foreground", children: tab.badge })) : null] }, tab.id))) }) }));
}
//# sourceMappingURL=top-tab-bar.js.map