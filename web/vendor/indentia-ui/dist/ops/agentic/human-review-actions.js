"use client";
import { jsxs as _jsxs, jsx as _jsx } from "react/jsx-runtime";
import { Badge } from "../../primitives/badge.js";
import { Button } from "../../primitives/button.js";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger, } from "../../primitives/tooltip.js";
import { cn } from "../../lib/utils.js";
function ActionButton({ action, fallbackTone, disabledReason, }) {
    const button = (_jsxs(Button, { variant: action.tone ?? fallbackTone, size: "sm", onClick: action.onAction, disabled: action.disabled, children: [action.icon, action.label] }));
    if (action.disabled && disabledReason) {
        return (_jsx(TooltipProvider, { children: _jsxs(Tooltip, { children: [_jsx(TooltipTrigger, { asChild: true, children: _jsx("span", { tabIndex: 0, className: "inline-flex", children: button }) }), _jsx(TooltipContent, { children: disabledReason })] }) }));
    }
    return button;
}
/**
 * C020 HumanReviewActions — confirm/dismiss/approve-knoppenrij voor
 * human-in-the-loop review. Ref screenshots 032/033/034/036/053
 * (Security Forge: "✕ Dismiss" outline + "✓ Confirm Finding" filled,
 * statusbadge "Pending Review").
 */
export function HumanReviewActions({ primaryAction, secondaryAction, status, statusTone = "secondary", disabledReason, className, }) {
    return (_jsxs("div", { className: cn("flex items-center gap-2", className), children: [status ? (_jsx(Badge, { variant: statusTone, className: "mr-1 uppercase tracking-wide", children: status })) : null, secondaryAction ? (_jsx(ActionButton, { action: secondaryAction, fallbackTone: "outline", disabledReason: disabledReason })) : null, _jsx(ActionButton, { action: primaryAction, fallbackTone: "default", disabledReason: disabledReason })] }));
}
//# sourceMappingURL=human-review-actions.js.map