/*
 * Adapted from Spectrum UI, components/spectrumui/command-search.tsx
 * https://github.com/arihantcodes/spectrum-ui @ 9962778e309d487952a05f704f0e2d4ed21389d4
 * Apache-2.0; see ../../../LICENSES/spectrum-ui.txt.
 * Changes: native controlled input, semantic tokens, explicit accessible name;
 * retains the search-row design; typewriter and demo palette removed.
 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { useId } from "react";
import { Search } from "lucide-react";
import { cn } from "../../lib/utils.js";
export function SearchField({ label, className, id, ...props }) {
    const generatedId = useId();
    return (_jsxs("div", { className: cn("relative min-w-0", className), children: [_jsx("label", { htmlFor: id ?? generatedId, className: "sr-only", children: label }), _jsx(Search, { "aria-hidden": "true", className: "pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" }), _jsx("input", { ...props, id: id ?? generatedId, type: "text", className: "h-10 w-full rounded-lg border border-input bg-background pl-9 pr-3 text-sm text-foreground shadow-sm placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50" })] }));
}
//# sourceMappingURL=search-field.js.map