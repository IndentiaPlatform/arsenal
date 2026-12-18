/**
 * BrowserSidebar — navigatiekolom van de Verkenner met drie secties:
 * Bronnen (adapters), Favorieten (pins van de gebruiker) en Zoekmappen
 * (virtuele views over metadata). Actieve locatie is gemarkeerd; hover op
 * een favoriet warmt de cache alvast (prefetch).
 */
"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import { Database, FolderSearch, Star, X } from "lucide-react";
import { cn } from "../../lib/utils.js";
function SectionLabel({ children }) {
    return (_jsx("div", { className: "px-2 pb-1 pt-3 text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: children }));
}
const itemClass = (active) => cn("flex w-full min-w-0 items-center gap-1.5 rounded-sm px-2 py-1 text-left text-xs", active
    ? "bg-accent font-medium text-accent-foreground"
    : "text-foreground hover:bg-muted/60");
export function BrowserSidebar({ controller: c, labels: t, adapters, views, }) {
    const loc = c.location;
    return (_jsxs("nav", { "aria-label": "Navigatie", className: "h-full overflow-y-auto p-1.5", children: [_jsx(SectionLabel, { children: t.sources }), _jsx("ul", { className: "flex flex-col gap-px", children: adapters.map((adapter) => {
                    const Icon = adapter.icon ?? Database;
                    const active = loc.type !== "view" && loc.adapterId === adapter.id;
                    return (_jsx("li", { children: _jsxs("button", { type: "button", className: itemClass(active), "aria-current": active ? "page" : undefined, onClick: () => c.navigate({ type: "path", adapterId: adapter.id, path: "/" }), children: [_jsx(Icon, { className: "size-3.5 shrink-0 text-muted-foreground", "aria-hidden": true }), _jsx("span", { className: "truncate", children: adapter.label })] }) }, adapter.id));
                }) }), c.favorites.length > 0 ? (_jsxs(_Fragment, { children: [_jsx(SectionLabel, { children: t.favorites }), _jsx("ul", { className: "flex flex-col gap-px", children: c.favorites.map((fav) => {
                            const active = loc.type === "path" &&
                                loc.adapterId === fav.adapterId &&
                                loc.path === fav.path;
                            return (_jsxs("li", { className: "group relative", children: [_jsxs("button", { type: "button", className: cn(itemClass(active), "pr-6"), "aria-current": active ? "page" : undefined, onClick: () => c.openFavorite(fav), onPointerEnter: () => {
                                            if (loc.type === "path" && loc.adapterId === fav.adapterId) {
                                                c.prefetch(fav.path);
                                            }
                                        }, children: [_jsx(Star, { className: "size-3.5 shrink-0 fill-chart-4 text-chart-4", "aria-hidden": true }), _jsx("span", { className: "truncate", children: fav.label })] }), _jsx("button", { type: "button", "aria-label": `${t.removeFavorite}: ${fav.label}`, onClick: () => c.removeFavorite(fav.id), className: "absolute right-1 top-1/2 flex size-4 -translate-y-1/2 items-center justify-center rounded-sm text-muted-foreground opacity-0 transition-opacity hover:text-foreground focus-visible:opacity-100 group-hover:opacity-100", children: _jsx(X, { className: "size-3", "aria-hidden": true }) })] }, fav.id));
                        }) })] })) : null, views && views.length > 0 ? (_jsxs(_Fragment, { children: [_jsx(SectionLabel, { children: t.views }), _jsx("ul", { className: "flex flex-col gap-px", children: views.map((view) => {
                            const Icon = view.icon ?? FolderSearch;
                            const active = loc.type === "view" && loc.viewId === view.id;
                            return (_jsx("li", { children: _jsxs("button", { type: "button", className: itemClass(active), "aria-current": active ? "page" : undefined, title: view.description, onClick: () => c.openView(view.id), children: [_jsx(Icon, { className: "size-3.5 shrink-0 text-muted-foreground", "aria-hidden": true }), _jsx("span", { className: "truncate", children: view.name })] }) }, view.id));
                        }) })] })) : null] }));
}
//# sourceMappingURL=browser-sidebar.js.map