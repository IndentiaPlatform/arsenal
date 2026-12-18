/** C005 BreadcrumbBar — contextpad met back-knop, favorite-ster, versie-chip en branch-picker — ref 002/031/032/037/044 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import * as React from "react";
import { ArrowLeft, Star } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Badge } from "../../primitives/badge.js";
import { Breadcrumb, BreadcrumbItem, BreadcrumbLink, BreadcrumbList, BreadcrumbPage, BreadcrumbSeparator, } from "../../primitives/breadcrumb.js";
import { Button } from "../../primitives/button.js";
export function BreadcrumbBar({ segments, onBack, backLabel, favorite = false, onFavoriteToggle, version, branchPicker, className, }) {
    return (_jsxs("div", { "data-slot": "breadcrumb-bar", className: cn("flex items-center gap-2 border-b border-border bg-background px-3 py-1.5", className), children: [onBack ? (_jsxs(Button, { variant: "ghost", size: "sm", onClick: onBack, "aria-label": backLabel ?? "Back", className: "h-6 gap-1 px-1.5 text-xs text-muted-foreground", children: [_jsx(ArrowLeft, { className: "size-3.5" }), backLabel] })) : null, _jsx(Breadcrumb, { className: "min-w-0 flex-1", children: _jsx(BreadcrumbList, { className: "flex-nowrap gap-1 text-xs sm:gap-1.5", children: segments.map((segment, index) => {
                        const key = segment.id ?? `${segment.label}-${index}`;
                        const last = index === segments.length - 1;
                        return (_jsxs(React.Fragment, { children: [_jsx(BreadcrumbItem, { children: last ? (_jsx(BreadcrumbPage, { className: "truncate font-medium", children: segment.label })) : segment.href || segment.onClick ? (_jsx(BreadcrumbLink, { href: segment.href, onClick: segment.onClick, className: "truncate", children: segment.label })) : (_jsx("span", { className: "truncate", children: segment.label })) }), !last ? _jsx(BreadcrumbSeparator, { className: "[&>svg]:size-3" }) : null] }, key));
                    }) }) }), onFavoriteToggle ? (_jsx("button", { type: "button", "aria-label": favorite ? "Remove favorite" : "Add favorite", "aria-pressed": favorite, onClick: () => onFavoriteToggle(!favorite), className: "flex size-6 shrink-0 items-center justify-center rounded-sm text-muted-foreground outline-none transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring", children: _jsx(Star, { className: cn("size-3.5", favorite && "fill-chart-4 text-chart-4") }) })) : null, version ? (_jsx(Badge, { variant: "outline", className: "h-5 shrink-0 rounded-sm px-1.5 font-mono text-[10px] text-muted-foreground", children: version })) : null, branchPicker ? (_jsx("div", { className: "flex shrink-0 items-center", children: branchPicker })) : null] }));
}
//# sourceMappingURL=breadcrumb-bar.js.map