import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { Braces } from "lucide-react";
import { cn } from "../../lib/utils.js";
/** Splits op de eerste whitespace in [sleutel, rest] voor de key/value-rij. */
function splitKeyValue(line) {
    const i = line.search(/\s/);
    return i === -1 ? [line, ""] : [line.slice(0, i), line.slice(i + 1)];
}
function KeyValueRow({ line }) {
    const [key, value] = splitKeyValue(line);
    return (_jsxs("div", { className: "flex items-baseline gap-3 font-mono text-xs", children: [_jsx("span", { className: "shrink-0 font-semibold text-foreground", children: key }), value ? _jsx("span", { className: "text-muted-foreground", children: value }) : null] }));
}
function CallingDots() {
    return (_jsx("span", { className: "flex items-center gap-1", "aria-hidden": true, children: [0, 150, 300].map((delay) => (_jsx("span", { className: "size-1 motion-safe:animate-pulse rounded-full bg-muted-foreground", style: { animationDelay: `${delay}ms` } }, delay))) }));
}
/**
 * C018 ToolCallBlock — technisch tool-call-paneel met query en
 * response/loading state. Ref screenshot 006 (NSCALE BOM-agent:
 * "TOOL CALL" → `fetchOne BomVersion` / `where clusterId = 'HELIOS-02-A'
 * ∧ status = 'In Review'` → "TOOL RESPONSE" → "Calling tool…").
 */
export function ToolCallBlock({ toolName, query, status, duration, errorMessage, children, className, }) {
    return (_jsxs("div", { className: cn("rounded-md border border-border bg-muted/40 px-3 py-2.5", className), children: [_jsxs("div", { className: "flex items-center justify-between gap-2", children: [_jsxs("span", { className: "flex items-center gap-1.5 text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: [_jsx(Braces, { className: "size-3", "aria-hidden": true }), "Tool call"] }), duration ? (_jsx("span", { className: "font-mono text-[10px] text-muted-foreground", children: duration })) : null] }), _jsxs("div", { className: "mt-2 flex flex-col gap-1", children: [_jsx(KeyValueRow, { line: toolName }), query ? _jsx(KeyValueRow, { line: query }) : null] }), _jsxs("div", { className: "mt-3 border-t border-border pt-2", children: [_jsx("span", { className: "text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: "Tool response" }), _jsx("div", { className: "mt-1.5 text-xs", children: status === "loading" ? (_jsxs("span", { className: "flex items-center gap-2 italic text-muted-foreground", role: "status", children: [_jsx(CallingDots, {}), "Calling tool\u2026"] })) : status === "error" ? (_jsx("span", { className: "font-mono text-destructive", role: "alert", children: errorMessage ?? "Tool call failed" })) : (children) })] })] }));
}
//# sourceMappingURL=tool-call-block.js.map