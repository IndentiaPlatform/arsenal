import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cva } from "class-variance-authority";
import { cn } from "../../lib/utils.js";
const statusBadgeVariants = cva("inline-flex w-fit shrink-0 items-center gap-1 border font-semibold whitespace-nowrap [&>svg]:size-3 [&>svg]:shrink-0", {
    variants: {
        variant: {
            live: "border-primary/30 bg-primary/15 text-tone-teal-fg",
            success: "border-chart-1/30 bg-chart-1/15 text-tone-teal-fg",
            warning: "border-chart-4/30 bg-chart-4/15 text-tone-amber-fg",
            critical: "border-destructive/30 bg-destructive/15 text-tone-red-fg",
            info: "border-chart-2/30 bg-chart-2/15 text-tone-cyan-fg",
            notional: "border-chart-3/30 bg-chart-3/15 text-tone-violet-fg",
            pending: "border-border bg-muted text-muted-foreground",
            neutral: "border-transparent bg-muted text-muted-foreground",
        },
        size: {
            sm: "px-1.5 py-px text-[9px]",
            md: "px-2 py-0.5 text-[11px]",
            lg: "px-2 py-0.5 text-xs",
        },
        shape: {
            badge: "rounded-sm",
            pill: "rounded-full",
        },
        textCase: {
            uppercase: "uppercase tracking-wide",
            normal: "normal-case tracking-normal",
        },
    },
    defaultVariants: {
        variant: "neutral",
        size: "md",
        shape: "badge",
        textCase: "uppercase",
    },
});
export function StatusBadge({ className, variant = "neutral", size = "md", shape = "badge", textCase = "uppercase", pulse, announce = false, icon, children, ...props }) {
    const showDot = pulse ?? variant === "live";
    return (_jsxs("span", { "data-slot": "status-badge", "data-variant": variant, role: announce ? "status" : undefined, "aria-live": announce ? "polite" : undefined, "aria-atomic": announce ? "true" : undefined, className: cn(statusBadgeVariants({ variant, size, shape, textCase }), className), ...props, children: [showDot ? (_jsxs("span", { className: "relative flex size-1.5 shrink-0", "aria-hidden": "true", children: [_jsx("span", { className: "absolute inline-flex h-full w-full motion-safe:animate-ping rounded-full bg-current opacity-60" }), _jsx("span", { className: "relative inline-flex size-1.5 rounded-full bg-current" })] })) : null, icon, children] }));
}
//# sourceMappingURL=status-badge.js.map