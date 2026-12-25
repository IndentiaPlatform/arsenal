import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { Circle, MapPin } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Badge } from "../../primitives/badge.js";
const chipTone = {
    neutral: "border-border bg-muted text-muted-foreground",
    primary: "border-primary/40 bg-primary/10 text-primary",
    destructive: "border-destructive/40 bg-destructive/10 text-destructive",
};
function EndpointRow({ endpoint, caption, icon, }) {
    return (_jsxs("div", { className: "flex items-start gap-2.5", children: [_jsx("span", { className: "z-10 mt-0.5 flex size-5 shrink-0 items-center justify-center rounded-full border border-border bg-background text-muted-foreground", children: icon }), _jsxs("div", { className: "flex min-w-0 flex-1 flex-col", children: [_jsx("span", { className: "text-[9px] font-semibold uppercase tracking-widest text-muted-foreground", children: caption }), _jsxs("span", { className: "flex items-baseline justify-between gap-2", children: [_jsx("span", { className: "truncate text-sm font-medium text-foreground", children: endpoint.label }), endpoint.time ? (_jsx("span", { className: "shrink-0 font-mono text-[10px] text-muted-foreground", children: endpoint.time })) : null] }), endpoint.address ? (_jsx("span", { className: "truncate text-xs text-muted-foreground", children: endpoint.address })) : null] })] }));
}
/**
 * C038 RouteCard (v1-minimaal) — pickup/delivery-kaart met verticale
 * tijdlijnconnector tussen beide endpoints en afstand/status-chips, naar de
 * Hertz transport-request "Route Details": pickup FLL Terminal → 1 miles →
 * delivery FLL Technician Bay, status "Awaiting Confirmation" + PRIORITY
 * (ref screenshot 015).
 */
export function RouteCard({ pickup, delivery, distance, chips = [], pickupLabel = "Pickup", deliveryLabel = "Delivery", className, }) {
    return (_jsxs("div", { className: cn("rounded-md border border-border bg-card px-3 py-3", className), children: [chips.length > 0 || distance ? (_jsxs("div", { className: "mb-2.5 flex flex-wrap items-center gap-1.5", children: [chips.map((chip) => (_jsx(Badge, { variant: "outline", className: cn("rounded-sm text-[10px] uppercase", chipTone[chip.tone ?? "neutral"]), children: chip.label }, chip.label))), distance ? (_jsx("span", { className: "ml-auto font-mono text-[10px] text-muted-foreground", children: distance })) : null] })) : null, _jsxs("div", { className: "relative flex flex-col gap-4", children: [_jsx("span", { "aria-hidden": true, className: "absolute top-2 bottom-2 left-2.5 w-px -translate-x-1/2 border-l border-dashed border-border" }), _jsx(EndpointRow, { endpoint: pickup, caption: pickupLabel, icon: _jsx(Circle, { className: "size-2.5", "aria-hidden": true }) }), _jsx(EndpointRow, { endpoint: delivery, caption: deliveryLabel, icon: _jsx(MapPin, { className: "size-3", "aria-hidden": true }) })] })] }));
}
//# sourceMappingURL=route-card.js.map