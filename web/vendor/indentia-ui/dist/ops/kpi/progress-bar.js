/** C012 ProgressBar — dunne voortgangsbalk met label/percentage en tonen — ref 001/002/050/052/053 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
import { Progress } from "../../primitives/progress.js";
const toneTrack = {
    default: "bg-primary/20",
    success: "bg-chart-1/20",
    warning: "bg-chart-4/20",
    critical: "bg-destructive/20",
    info: "bg-chart-2/20",
};
const toneIndicator = {
    default: "[&_[data-slot=progress-indicator]]:bg-primary",
    success: "[&_[data-slot=progress-indicator]]:bg-chart-1",
    warning: "[&_[data-slot=progress-indicator]]:bg-chart-4",
    critical: "[&_[data-slot=progress-indicator]]:bg-destructive",
    info: "[&_[data-slot=progress-indicator]]:bg-chart-2",
};
export function ProgressBar({ value, label, showPercent, tone = "default", animated, className, }) {
    const clamped = Math.max(0, Math.min(100, value));
    const percentVisible = showPercent ?? Boolean(label);
    return (_jsxs("div", { "data-slot": "progress-bar", className: cn("flex flex-col gap-1", className), children: [label || percentVisible ? (_jsxs("div", { className: "flex items-baseline justify-between gap-2", children: [_jsx("span", { className: "truncate text-[10px] font-semibold tracking-wider text-muted-foreground uppercase", children: label }), percentVisible ? (_jsxs("span", { className: "text-xs font-medium tabular-nums text-foreground", children: [Math.round(clamped), "%"] })) : null] })) : null, _jsxs("div", { className: "relative", children: [_jsx(Progress, { value: clamped, "aria-label": label, className: cn("h-1.5", toneTrack[tone], toneIndicator[tone]) }), animated ? (_jsx("div", { "aria-hidden": "true", className: "pointer-events-none absolute inset-y-0 left-0 motion-safe:animate-pulse overflow-hidden rounded-full bg-[repeating-linear-gradient(45deg,var(--color-background)_0_4px,transparent_4px_8px)] opacity-25", style: { width: `${clamped}%` } })) : null] })] }));
}
//# sourceMappingURL=progress-bar.js.map