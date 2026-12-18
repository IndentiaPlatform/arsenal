"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { Check, Copy, Terminal } from "lucide-react";
import { useCopyFeedback } from "../../hooks/use-copy-feedback.js";
import { Button } from "../../primitives/button.js";
import { cn } from "../../lib/utils.js";
/**
 * C049 CodeBlock — monospace command/script-blok met header-tag en
 * copy-actie; bewust zonder syntax-highlighting-dependency. Ref
 * screenshot 036 (Security Forge remediation: "🖥 SHELL"-header met
 * copy-icoon boven een donker git/claude-mcp-scriptblok).
 */
export function CodeBlock({ code, language = "shell", wrap = false, copyable = true, className, }) {
    const { copy, feedback } = useCopyFeedback(2000);
    const status = feedback?.text === code ? feedback.status : undefined;
    return (_jsxs("div", { className: cn("overflow-hidden rounded-md border border-border", className), children: [_jsxs("div", { className: "flex items-center justify-between gap-2 border-b border-border bg-muted px-3 py-1.5", children: [_jsxs("span", { className: "flex items-center gap-1.5 text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: [_jsx(Terminal, { className: "size-3", "aria-hidden": true }), language] }), copyable ? (_jsxs("div", { className: "flex items-center gap-1", children: [_jsx("span", { role: "status", className: status === "failed" ? "text-xs text-tone-red-fg" : "sr-only", children: status === "copied" ? "Copied" : status === "failed" ? "Copy failed" : "" }), _jsx(Button, { type: "button", variant: "ghost", size: "icon-xs", onClick: () => void copy(code), "aria-label": "Copy to clipboard", children: status === "copied" ? _jsx(Check, { className: "text-chart-1", "aria-hidden": true }) : _jsx(Copy, { "aria-hidden": true }) })] })) : null] }), _jsx("pre", { className: cn("bg-muted/50 px-3 py-2.5 font-mono text-xs leading-relaxed text-foreground", wrap ? "whitespace-pre-wrap break-words" : "overflow-x-auto"), children: _jsx("code", { children: code }) })] }));
}
//# sourceMappingURL=code-block.js.map