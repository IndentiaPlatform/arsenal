"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
import { TagChipRow } from "./tag-chip.js";
export function BookmarkCard({ title, url, domain, description, imageUrl, faviconUrl, dominantColor, tags = [], favourite, selected, onOpen, onTagClick, actions, className, }) {
    const accent = dominantColor ?? undefined;
    return (_jsxs("div", { className: cn("group relative flex w-full flex-col overflow-hidden rounded-xl border bg-card text-card-foreground shadow-sm transition hover:shadow-md", selected && "ring-2 ring-primary", onOpen && "cursor-pointer", className), ...(onOpen
            ? {
                role: "button",
                tabIndex: 0,
                onClick: onOpen,
                onKeyDown: (e) => {
                    if (e.key === "Enter")
                        onOpen();
                },
            }
            : {}), children: [imageUrl ? (_jsx("img", { src: imageUrl, alt: "", loading: "lazy", className: "h-40 w-full object-cover" })) : (_jsx("div", { className: "h-1.5 w-full", style: { backgroundColor: accent ?? "var(--border)" } })), favourite && (_jsx("span", { className: "absolute left-2 top-2 text-chart-4", "aria-hidden": true, children: "\u2605" })), actions && (_jsx("div", { className: "absolute right-2 top-2 opacity-0 transition group-hover:opacity-100", children: actions })), _jsxs("div", { className: "flex flex-1 flex-col gap-2 p-3", children: [tags.length > 0 && (_jsx(TagChipRow, { tags: tags, max: 6, ...(onTagClick ? { onTagClick } : {}) })), _jsxs("div", { className: "flex items-start gap-2", children: [faviconUrl && (_jsx("img", { src: faviconUrl, alt: "", loading: "lazy", className: "mt-0.5 size-4 shrink-0 rounded" })), _jsx("h3", { className: "line-clamp-2 text-sm font-semibold leading-snug", children: title || domain || url || "Untitled" })] }), description && (_jsx("p", { className: "line-clamp-3 text-xs text-muted-foreground", children: description })), (domain || url) && (_jsx("span", { className: "mt-auto truncate text-[11px] text-muted-foreground", children: domain || url }))] })] }));
}
//# sourceMappingURL=bookmark-card.js.map