"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
import { toneBlockClass } from "./tones.js";
function defaultFormatHour(hour) {
    const h = ((hour + 11) % 12) + 1;
    return `${h} ${hour < 12 ? "AM" : "PM"}`;
}
/**
 * C028 ScheduleBoard — timeline/Gantt-lite met resources als rijen, een
 * uren-as en assignment-blokken op een puur CSS-grid (geen dnd-dependency).
 * Ref 041/042 (USG dispatch board: technician-rijen met work-order-blokken).
 */
export function ScheduleBoard({ resources, assignments, startHour = 8, endHour = 18, formatHour = defaultFormatHour, selectedId, onSlotClick, className, }) {
    const totalHours = Math.max(endHour - startHour, 1);
    const hours = Array.from({ length: totalHours }, (_, i) => startHour + i);
    const pct = (h) => `${((h - startHour) / totalHours) * 100}%`;
    return (_jsx("div", { className: cn("overflow-x-auto rounded-md border border-border bg-card", className), children: _jsxs("div", { className: "grid min-w-[640px]", style: { gridTemplateColumns: "10rem 1fr" }, children: [_jsx("div", { className: "border-b border-border", "aria-hidden": true }), _jsx("div", { className: "grid border-b border-border", style: { gridTemplateColumns: `repeat(${totalHours}, 1fr)` }, children: hours.map((h) => (_jsx("div", { className: "border-l border-border/60 px-1 py-1 text-[10px] font-semibold uppercase tracking-wide text-muted-foreground", children: formatHour(h) }, h))) }), resources.map((resource) => {
                    const rowAssignments = assignments.filter((a) => a.resourceId === resource.id && a.end > startHour && a.start < endHour);
                    return (_jsxs("div", { className: "contents", children: [_jsxs("div", { className: "flex flex-col justify-center border-b border-border/60 px-2 py-1.5", children: [_jsx("span", { className: "truncate text-xs font-medium text-foreground", children: resource.label }), resource.sublabel ? (_jsx("span", { className: "truncate text-[10px] text-muted-foreground", children: resource.sublabel })) : null] }), _jsxs("div", { className: "relative h-11 border-b border-border/60", children: [_jsx("div", { "aria-hidden": true, className: "absolute inset-0 grid", style: { gridTemplateColumns: `repeat(${totalHours}, 1fr)` }, children: hours.map((h) => (_jsx("div", { className: "border-l border-border/40" }, h))) }), rowAssignments.map((a) => {
                                        const clampedStart = Math.max(a.start, startHour);
                                        const clampedEnd = Math.min(a.end, endHour);
                                        const selected = a.id === selectedId;
                                        return (_jsxs("button", { type: "button", onClick: () => onSlotClick?.(a), "aria-pressed": selected, title: `${a.label}${a.sublabel ? ` — ${a.sublabel}` : ""}`, style: {
                                                left: pct(clampedStart),
                                                width: `${((clampedEnd - clampedStart) / totalHours) * 100}%`,
                                            }, className: cn("absolute inset-y-1 overflow-hidden rounded border px-1.5 text-left transition-shadow", toneBlockClass[a.tone ?? "cyan"], selected && "ring-2 ring-ring"), children: [_jsx("span", { className: "block truncate text-[10px] font-semibold leading-tight text-foreground", children: a.label }), a.sublabel ? (_jsx("span", { className: "block truncate text-[9px] leading-tight text-muted-foreground", children: a.sublabel })) : null] }, a.id));
                                    })] })] }, resource.id));
                })] }) }));
}
//# sourceMappingURL=schedule-board.js.map