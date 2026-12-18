/**
 * AddressBar — de adresbalk van de Verkenner: back/forward/omhoog,
 * breadcrumb-pad, zoekveld (als de bron zoeken ondersteunt), favoriet-ster,
 * ververs-knop en lijst/raster-toggle.
 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import * as React from "react";
import { ArrowLeft, ArrowRight, ArrowUp, LayoutGrid, List, RefreshCw, Search, Star, } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Breadcrumb, BreadcrumbItem, BreadcrumbLink, BreadcrumbList, BreadcrumbPage, BreadcrumbSeparator, } from "../../primitives/breadcrumb.js";
import { Button } from "../../primitives/button.js";
import { ToggleGroup, ToggleGroupItem } from "../../primitives/toggle-group.js";
import { buildBreadcrumbs, } from "./use-file-browser.js";
const NAV_BUTTON_CLASS = "h-6 w-6 shrink-0 p-0 text-muted-foreground";
export function AddressBar({ controller: c, labels: t, adapters, views, }) {
    const loc = c.location;
    const caps = c.currentAdapter?.capabilities;
    const segments = buildBreadcrumbs(loc, adapters, views, t);
    const [query, setQuery] = React.useState("");
    const atRoot = loc.type === "path" && loc.path === "/";
    const iconButton = (label, disabled, onClick, icon) => (_jsx(Button, { type: "button", variant: "ghost", size: "sm", "aria-label": label, title: label, disabled: disabled, onClick: onClick, className: NAV_BUTTON_CLASS, children: icon }));
    return (_jsxs("div", { className: "flex items-center gap-1 border-b border-border bg-background px-2 py-1", children: [iconButton(t.back, !c.canGoBack, () => c.goBack(), _jsx(ArrowLeft, { className: "size-3.5" })), iconButton(t.forward, !c.canGoForward, () => c.goForward(), _jsx(ArrowRight, { className: "size-3.5" })), iconButton(t.up, atRoot || loc.type === "view", () => c.goUp(), _jsx(ArrowUp, { className: "size-3.5" })), _jsx(Breadcrumb, { className: "min-w-0 flex-1", children: _jsx(BreadcrumbList, { className: "flex-nowrap gap-1 overflow-hidden text-xs sm:gap-1", children: segments.map((segment, index) => {
                        const last = index === segments.length - 1;
                        return (_jsxs(React.Fragment, { children: [_jsx(BreadcrumbItem, { children: last ? (_jsx(BreadcrumbPage, { className: "truncate font-medium", children: segment.label })) : (_jsx(BreadcrumbLink, { href: "#", onClick: (e) => {
                                            e.preventDefault();
                                            if (segment.adapterId && segment.path) {
                                                c.navigate({
                                                    type: "path",
                                                    adapterId: segment.adapterId,
                                                    path: segment.path,
                                                });
                                            }
                                        }, className: "truncate", children: segment.label })) }), !last ? (_jsx(BreadcrumbSeparator, { className: "[&>svg]:size-3" })) : null] }, `${segment.label}-${index}`));
                    }) }) }), caps?.search ? (_jsxs("form", { role: "search", className: "relative hidden shrink-0 sm:block", onSubmit: (e) => {
                    e.preventDefault();
                    c.search(query);
                }, children: [_jsx(Search, { className: "pointer-events-none absolute left-1.5 top-1/2 size-3 -translate-y-1/2 text-muted-foreground", "aria-hidden": true }), _jsx("input", { type: "search", value: query, onChange: (e) => setQuery(e.target.value), placeholder: t.searchPlaceholder, "aria-label": t.searchPlaceholder, className: "h-6 w-44 rounded-md border border-input bg-background pl-6 pr-2 text-xs outline-none placeholder:text-muted-foreground focus-visible:ring-1 focus-visible:ring-ring" })] })) : null, loc.type === "path" ? (_jsx("button", { type: "button", "aria-label": c.isFavoriteCurrent ? t.removeFavorite : t.addFavorite, "aria-pressed": c.isFavoriteCurrent, title: c.isFavoriteCurrent ? t.removeFavorite : t.addFavorite, onClick: () => c.toggleFavorite(), className: "flex size-6 shrink-0 items-center justify-center rounded-sm text-muted-foreground outline-none transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring", children: _jsx(Star, { className: cn("size-3.5", c.isFavoriteCurrent && "fill-chart-4 text-chart-4") }) })) : null, iconButton(t.refresh, false, () => c.refresh(), _jsx(RefreshCw, { className: cn("size-3.5", c.listing.refreshing && "animate-spin") })), _jsxs(ToggleGroup, { type: "single", value: c.viewMode, onValueChange: (value) => {
                    if (value === "list" || value === "grid")
                        c.setViewMode(value);
                }, className: "shrink-0", children: [_jsx(ToggleGroupItem, { value: "list", "aria-label": t.listView, title: t.listView, className: "h-6 w-6 px-0", children: _jsx(List, { className: "size-3.5" }) }), _jsx(ToggleGroupItem, { value: "grid", "aria-label": t.gridView, title: t.gridView, className: "h-6 w-6 px-0", children: _jsx(LayoutGrid, { className: "size-3.5" }) })] })] }));
}
//# sourceMappingURL=address-bar.js.map