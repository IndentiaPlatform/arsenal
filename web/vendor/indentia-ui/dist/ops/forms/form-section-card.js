import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
/**
 * C050-deel FormSectionCard — sectiekader met icoon + titelkop voor
 * formulierblokken zoals "Select Releases to recall", "Description" en
 * "Roll-off strategy" in de Apollo-recall (ref screenshot 035).
 */
export function FormSectionCard({ icon: Icon, title, description, learnMore, children, className, }) {
    return (_jsxs("section", { className: cn("rounded-md border border-border bg-card", className), children: [_jsxs("header", { className: "flex items-start justify-between gap-3 border-b border-border px-3 py-2.5", children: [_jsxs("div", { className: "flex min-w-0 items-start gap-2", children: [Icon ? _jsx(Icon, { className: "mt-0.5 size-4 shrink-0 text-muted-foreground", "aria-hidden": true }) : null, _jsxs("div", { className: "flex min-w-0 flex-col gap-0.5", children: [_jsx("h3", { className: "text-sm font-semibold text-foreground", children: title }), description ? (_jsx("p", { className: "text-xs text-muted-foreground", children: description })) : null] })] }), learnMore ? _jsx("div", { className: "shrink-0 text-xs text-muted-foreground", children: learnMore }) : null] }), _jsx("div", { className: "px-3 py-3", children: children })] }));
}
//# sourceMappingURL=form-section-card.js.map