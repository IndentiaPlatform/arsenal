"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { X } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { toneSoftClass } from "./tones.js";
const TONES = ["teal", "cyan", "violet", "amber", "slate"];
/** Deterministic tone for an untyped tag so colours stay stable across renders. */
export function toneForLabel(label) {
    let h = 0;
    for (let i = 0; i < label.length; i++) {
        h = (h * 31 + label.charCodeAt(i)) >>> 0;
    }
    return TONES[h % TONES.length];
}
export function TagChip({ label, tone, color, onClick, onRemove, icon, className, }) {
    const interactive = Boolean(onClick);
    // ~15% alpha background + solid text from the hex colour when provided.
    const style = color
        ? { backgroundColor: `${color}26`, color }
        : undefined;
    return (_jsxs("span", { className: cn("inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-xs font-medium whitespace-nowrap", !color && toneSoftClass[tone ?? toneForLabel(label)], interactive && "cursor-pointer transition hover:opacity-80", className), style: style, ...(interactive
            ? {
                role: "button",
                tabIndex: 0,
                onClick,
                onKeyDown: (e) => {
                    if (e.key === "Enter" || e.key === " ")
                        onClick?.();
                },
            }
            : {}), children: [icon, label, onRemove && (_jsx("button", { type: "button", "aria-label": `Remove ${label}`, onClick: (e) => {
                    e.stopPropagation();
                    onRemove();
                }, className: "-mr-0.5 ml-0.5 rounded-full opacity-60 hover:opacity-100", children: _jsx(X, { className: "size-3" }) }))] }));
}
export function TagChipRow({ tags, max, onTagClick, className, }) {
    if (tags.length === 0)
        return null;
    const shown = max ? tags.slice(0, max) : tags;
    const extra = tags.length - shown.length;
    return (_jsxs("div", { className: cn("flex flex-wrap gap-1", className), children: [shown.map((t, i) => (_jsx(TagChip, { label: t.name, ...(t.color ? { color: t.color } : {}), ...(onTagClick ? { onClick: () => onTagClick(t) } : {}) }, t.id ?? `${t.name}-${i}`))), extra > 0 && (_jsxs("span", { className: "self-center text-xs text-muted-foreground", children: ["+", extra] }))] }));
}
//# sourceMappingURL=tag-chip.js.map