/** C008 MetricCard — KPI-tegel met waarde, label, trend — ref 002/011/014/021/055 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { ArrowDownRight, ArrowUpRight, Minus } from "lucide-react";
import { cn } from "../../lib/utils.js";
const trendToneClass = {
    positive: "text-chart-1",
    negative: "text-destructive",
    neutral: "text-muted-foreground",
};
const trendIcon = {
    up: ArrowUpRight,
    down: ArrowDownRight,
    flat: Minus,
};
export function MetricCard({ value, label, subtitle, trend, icon, dense, onClick, className, }) {
    const Root = onClick ? "button" : "div";
    const tone = trend?.tone ??
        (trend?.direction === "up"
            ? "positive"
            : trend?.direction === "down"
                ? "negative"
                : "neutral");
    const TrendIcon = trend ? trendIcon[trend.direction] : null;
    return (_jsxs(Root, { type: onClick ? "button" : undefined, onClick: onClick, "data-slot": "metric-card", className: cn("flex min-w-0 flex-col gap-0.5 text-left", dense ? "px-3 py-1.5" : "px-4 py-2.5", onClick &&
            "cursor-pointer rounded-sm outline-none transition-colors hover:bg-accent/50 focus-visible:ring-2 focus-visible:ring-ring", className), children: [_jsxs("span", { className: "flex items-center gap-1.5 text-[10px] font-semibold tracking-wider text-muted-foreground uppercase", children: [icon ? (_jsx("span", { className: "shrink-0 [&>svg]:size-3", "aria-hidden": "true", children: icon })) : null, _jsx("span", { className: "truncate", children: label })] }), _jsxs("span", { className: "flex items-baseline gap-1.5", children: [_jsx("span", { "data-slot": "metric-value", className: cn("font-semibold tracking-tight tabular-nums text-foreground", dense ? "text-lg" : "text-2xl"), children: value }), trend && TrendIcon ? (_jsxs("span", { className: cn("inline-flex items-center gap-0.5 text-xs font-medium tabular-nums", trendToneClass[tone]), children: [_jsx(TrendIcon, { className: "size-3.5" }), trend.value] })) : null] }), subtitle ? (_jsx("span", { className: "truncate text-[10px] text-muted-foreground", children: subtitle })) : null] }));
}
//# sourceMappingURL=metric-card.js.map