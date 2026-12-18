"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import * as React from "react";
import { cn } from "../../lib/utils.js";
import { Label } from "../../primitives/label.js";
import { Textarea } from "../../primitives/textarea.js";
/**
 * C050-deel CharCountTextarea — textarea met karakterteller rechtsonder,
 * zoals het Apollo-recall "Description"-veld met "(45 / 500)"
 * (ref screenshot 035).
 */
export function CharCountTextarea({ value, onChange, maxLength, label, description, placeholder, disabled, id, className, }) {
    const reactId = React.useId();
    const fieldId = id ?? reactId;
    return (_jsxs("div", { className: cn("flex flex-col gap-1.5", className), children: [label ? (_jsx(Label, { htmlFor: fieldId, className: "text-sm font-medium text-foreground", children: label })) : null, description ? (_jsx("p", { className: "text-xs text-muted-foreground", children: description })) : null, _jsxs("div", { className: "relative", children: [_jsx(Textarea, { id: fieldId, value: value, maxLength: maxLength, placeholder: placeholder, disabled: disabled, onChange: (event) => onChange?.(event.target.value.slice(0, maxLength)), className: "pb-6 text-sm" }), _jsxs("span", { "aria-live": "polite", className: "pointer-events-none absolute right-2.5 bottom-1.5 font-mono text-[10px] text-muted-foreground", children: ["(", value.length, " / ", maxLength, ")"] })] })] }));
}
//# sourceMappingURL=char-count-textarea.js.map