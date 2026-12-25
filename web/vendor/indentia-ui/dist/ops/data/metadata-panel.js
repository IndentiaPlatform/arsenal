"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import { Check, Copy } from "lucide-react";
import { useCopyFeedback } from "../../hooks/use-copy-feedback.js";
import { cn } from "../../lib/utils.js";
import { Separator } from "../../primitives/separator.js";
/**
 * C031 MetadataPanel — right-rail met key/value-properties per sectie,
 * copy-knoppen, links, empty states en edit-slots. Ref 035 (Apollo
 * Properties/Details/Recall links), 050/053.
 */
export function MetadataPanel({ sections, className }) {
    const { copy, feedback } = useCopyFeedback(1500);
    return (_jsx("div", { className: cn("rounded-md border border-border bg-card", className), children: sections.map((section, si) => {
            const key = section.id ?? section.title;
            const hasFields = (section.fields?.length ?? 0) > 0;
            return (_jsxs("div", { children: [si > 0 ? _jsx(Separator, {}) : null, _jsxs("section", { "aria-label": section.title, className: "px-3 py-2.5", children: [_jsxs("div", { className: "flex items-center gap-1.5", children: [section.icon ? (_jsx("span", { "aria-hidden": true, className: "text-muted-foreground [&>svg]:size-3.5", children: section.icon })) : null, _jsx("h3", { className: "text-[11px] font-semibold uppercase tracking-wide text-muted-foreground", children: section.title }), section.action ? _jsx("div", { className: "ml-auto", children: section.action }) : null] }), hasFields ? (_jsx("dl", { className: "mt-1.5 flex flex-col gap-1", children: section.fields.map((field) => {
                                    const fieldKey = `${key}:${field.label}`;
                                    const text = field.copyValue ?? (typeof field.value === "string" ? field.value : "");
                                    const status = feedback?.key === fieldKey && feedback.text === text
                                        ? feedback.status
                                        : undefined;
                                    return (_jsxs("div", { className: "flex items-baseline gap-2 text-xs", children: [_jsx("dt", { className: "shrink-0 text-muted-foreground", children: field.label }), _jsxs("dd", { className: "ml-auto flex min-w-0 items-center gap-1 text-right font-medium text-foreground", children: [field.href !== undefined ? (_jsx("a", { href: field.href, className: "truncate text-primary hover:underline", children: field.value })) : (_jsx("span", { className: "truncate", children: field.value })), field.copyable ? (_jsxs(_Fragment, { children: [_jsx("span", { role: "status", className: status === "failed" ? "shrink-0 font-normal text-tone-red-fg" : "sr-only", children: status === "copied" ? "Copied" : status === "failed" ? "Copy failed" : "" }), _jsx("button", { type: "button", onClick: () => void copy(text, fieldKey), "aria-label": `Copy ${field.label}`, className: "shrink-0 rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground", children: status === "copied" ? (_jsx(Check, { className: "size-3 text-chart-1", "aria-hidden": true })) : (_jsx(Copy, { className: "size-3", "aria-hidden": true })) })] })) : null] })] }, field.label));
                                }) })) : (_jsx("p", { className: "mt-1.5 text-[11px] leading-snug text-muted-foreground", children: section.emptyState ?? "No data" }))] })] }, key));
        }) }));
}
//# sourceMappingURL=metadata-panel.js.map