import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { Progress } from "../../primitives/progress.js";
import { Skeleton } from "../../primitives/skeleton.js";
import { Spinner } from "../../primitives/spinner.js";
import { cn } from "../../lib/utils.js";
function ToolCallDots() {
    return (_jsx("span", { className: "flex items-center gap-1", "aria-hidden": true, children: [0, 150, 300].map((delay) => (_jsx("span", { className: "size-1.5 motion-safe:animate-pulse rounded-full bg-muted-foreground", style: { animationDelay: `${delay}ms` } }, delay))) }));
}
/**
 * C034 LoadingState — spinner/skeleton/progress/"calling tool"-varianten
 * met boodschap en optionele blokkerende overlay. Ref screenshots
 * 006/034/038/052/053 (NSCALE "Calling tool…", Security Forge runs).
 */
export function LoadingState({ variant = "spinner", message, submessage, progress, lines = 3, blocking = false, className, }) {
    let body;
    if (variant === "skeleton") {
        body = (_jsx("div", { className: "flex w-full flex-col gap-2", children: Array.from({ length: lines }, (_, i) => (_jsx(Skeleton, { className: "h-3", style: { width: `${100 - (i % 3) * 15}%` } }, i))) }));
    }
    else if (variant === "progress") {
        body = (_jsxs("div", { className: "flex w-full flex-col gap-2", children: [_jsxs("div", { className: "flex items-center justify-between gap-2", children: [message ? (_jsx("span", { className: "text-xs text-foreground", children: message })) : null, typeof progress === "number" ? (_jsxs("span", { className: "font-mono text-[10px] text-muted-foreground", children: [Math.round(progress), "%"] })) : null] }), _jsx(Progress, { value: progress ?? 0 }), submessage ? (_jsx("span", { className: "text-[10px] text-muted-foreground", children: submessage })) : null] }));
    }
    else if (variant === "tool-call") {
        body = (_jsxs("div", { className: "flex flex-col gap-1", children: [_jsxs("span", { className: "flex items-center gap-2 text-xs italic text-muted-foreground", children: [_jsx(ToolCallDots, {}), message ?? "Calling tool…"] }), submessage ? (_jsx("span", { className: "pl-7 text-[10px] text-muted-foreground", children: submessage })) : null] }));
    }
    else {
        body = (_jsxs("div", { className: "flex items-center gap-2.5", children: [_jsx(Spinner, { className: "text-muted-foreground" }), _jsxs("div", { className: "flex flex-col", children: [message ? _jsx("span", { className: "text-xs text-foreground", children: message }) : null, submessage ? (_jsx("span", { className: "text-[10px] text-muted-foreground", children: submessage })) : null] })] }));
    }
    if (blocking) {
        return (_jsx("div", { role: "status", "aria-live": "polite", className: cn("absolute inset-0 z-50 flex items-center justify-center bg-background/80 backdrop-blur-sm", className), children: body }));
    }
    return (_jsx("div", { role: "status", "aria-live": "polite", className: cn("flex items-center", className), children: body }));
}
//# sourceMappingURL=loading-state.js.map