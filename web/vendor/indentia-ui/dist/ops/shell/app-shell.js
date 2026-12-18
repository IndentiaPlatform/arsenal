import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
import { StatusBadge } from "../kpi/status-badge.js";
const defaultEnvironmentVariant = {
    LIVE: "live",
    BETA: "info",
    NOTIONAL: "notional",
    DEV: "pending",
};
export function AppShell({ brand, module, environment, topActions, user, rail, secondaryNav, skipLinkLabel = "Direct naar inhoud", children, className, }) {
    const environmentVariant = environment?.variant ??
        (environment ? (defaultEnvironmentVariant[environment.label] ?? "neutral") : undefined);
    return (_jsxs("div", { "data-slot": "app-shell", className: cn("grid h-full min-h-0 w-full grid-rows-[auto_minmax(0,1fr)] bg-background text-foreground", className), children: [_jsx("a", { href: "#iu-main", className: "sr-only focus:not-sr-only focus:absolute focus:left-2 focus:top-2 focus:z-50 focus:rounded-md focus:border focus:border-border focus:bg-background focus:p-2 focus:text-sm focus:text-foreground", children: skipLinkLabel }), _jsxs("header", { className: "flex h-12 items-center gap-3 border-b border-border bg-sidebar px-3 text-sidebar-foreground", children: [brand ? _jsx("div", { className: "flex shrink-0 items-center gap-2", children: brand }) : null, brand && module ? _jsx("div", { className: "h-5 w-px shrink-0 bg-border", "aria-hidden": "true" }) : null, module ? (_jsx("h1", { className: "truncate text-sm font-semibold tracking-wide", children: module })) : null, environment ? (_jsx(StatusBadge, { size: "sm", variant: environmentVariant, children: environment.label })) : null, _jsx("div", { className: "ml-auto flex items-center gap-2", children: topActions }), user ? _jsx("div", { className: "flex shrink-0 items-center gap-2", children: user }) : null] }), _jsxs("div", { className: "grid min-h-0 grid-cols-[auto_auto_minmax(0,1fr)]", children: [_jsx("div", { className: "flex min-h-0", children: rail }), _jsx("div", { className: "flex min-h-0", children: secondaryNav }), _jsx("main", { id: "iu-main", tabIndex: -1, className: "relative min-h-0 min-w-0 overflow-auto", children: children })] })] }));
}
//# sourceMappingURL=app-shell.js.map