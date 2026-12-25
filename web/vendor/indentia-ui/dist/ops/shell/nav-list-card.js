/*
 * Adapted from Spectrum UI, components/spectrumui/nav-list-card.tsx
 * https://github.com/arihantcodes/spectrum-ui @ 9962778e309d487952a05f704f0e2d4ed21389d4
 * Apache-2.0; see ../../../LICENSES/spectrum-ui.txt.
 * Changes: semantic tokens, required data, accessible links, router render slot;
 * decorative motion and demo defaults removed.
 */
"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import { useId } from "react";
import { ChevronRight } from "lucide-react";
import { cn } from "../../lib/utils.js";
export function NavListCard({ title, items, className, renderLink }) {
    const headingId = useId();
    return (_jsxs("nav", { "aria-labelledby": headingId, "data-slot": "nav-list-card", className: cn("min-w-0 rounded-xl border border-border bg-card p-1.5 text-card-foreground", className), children: [_jsx("h2", { id: headingId, className: "px-3 py-2 text-sm font-semibold", children: title }), _jsx("ul", { className: "space-y-0.5", children: items.map((item) => {
                    const props = {
                        className: "group flex min-h-11 items-center gap-3 rounded-lg px-3 py-2 text-sm transition-colors hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring motion-reduce:transition-none",
                        children: _jsxs(_Fragment, { children: [item.icon ? _jsx("span", { "aria-hidden": "true", className: "shrink-0 text-primary [&_svg]:size-4", children: item.icon }) : null, _jsxs("span", { className: "min-w-0 flex-1", children: [_jsx("span", { className: "block font-medium", children: item.label }), item.description ? _jsx("span", { className: "mt-0.5 block text-xs text-muted-foreground", children: item.description }) : null] }), item.meta ? _jsx("span", { className: "shrink-0 text-xs text-muted-foreground", children: item.meta }) : null, _jsx(ChevronRight, { "aria-hidden": "true", className: "size-3.5 shrink-0 text-muted-foreground" })] }),
                    };
                    return _jsx("li", { children: renderLink ? renderLink(item, props) : _jsx("a", { href: item.href, ...props }) }, item.id);
                }) })] }));
}
//# sourceMappingURL=nav-list-card.js.map