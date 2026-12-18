"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { Check, CircleAlert, Loader2 } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Button } from "../../primitives/button.js";
import { Progress } from "../../primitives/progress.js";
const stepIcon = {
    pending: _jsx("span", { className: "size-2 rounded-full border border-border", "aria-hidden": true }),
    active: _jsx(Loader2, { className: "size-3 motion-safe:animate-spin text-primary", "aria-hidden": true }),
    done: _jsx(Check, { className: "size-3 text-primary", "aria-hidden": true }),
    error: _jsx(CircleAlert, { className: "size-3 text-destructive", "aria-hidden": true }),
};
/**
 * C045 ExtractionStatusPanel — OCR/extractie-status met stappen ("Extracting
 * Document Metadata… / Reading uploaded document…"), geëxtraheerde velden
 * (State/County/Farm/Tract) en Approve/Enter Manually-acties in
 * HumanReviewActions-stijl, naar Landmark Vision (ref screenshot 053).
 */
export function ExtractionStatusPanel({ steps, fields, progress, onApprove, onManual, approveLabel = "Approve", manualLabel = "Enter Manually", approveDisabled, className, }) {
    const errorStep = steps.find((step) => step.status === "error");
    const activeStep = steps.find((step) => step.status === "active");
    const stepAnnouncement = errorStep
        ? `Stap ${errorStep.label}: mislukt`
        : activeStep
            ? `Stap ${activeStep.label}: bezig`
            : "";
    return (_jsxs("div", { className: cn("flex flex-col gap-3 rounded-md border border-border bg-card px-3 py-3", className), children: [_jsx("span", { role: "status", className: "sr-only", children: stepAnnouncement }), fields.length > 0 ? (_jsx("dl", { className: "grid grid-cols-2 gap-x-6 gap-y-1.5", children: fields.map((field) => (_jsxs("div", { className: "flex items-baseline gap-1.5", children: [_jsx("dt", { className: "text-xs text-muted-foreground", children: field.label }), _jsxs("dd", { className: "flex items-baseline gap-1.5 text-xs font-medium text-foreground", children: [field.value ?? _jsx("span", { className: "text-muted-foreground", children: "\u2014" }), field.confidence !== undefined ? (_jsxs("span", { className: "font-mono text-[10px] text-muted-foreground", children: [Math.round(field.confidence * 100), "%"] })) : null] })] }, field.label))) })) : null, _jsx("ol", { className: "flex flex-col gap-1 rounded-md border border-border bg-muted/40 px-2.5 py-2", children: steps.map((step) => (_jsxs("li", { className: "flex items-center gap-2", children: [_jsx("span", { className: "flex size-3.5 items-center justify-center", children: stepIcon[step.status] }), _jsx("span", { className: cn("text-xs", step.status === "active" && "font-medium text-foreground", step.status === "done" && "text-muted-foreground", step.status === "pending" && "text-muted-foreground", step.status === "error" && "text-destructive"), children: step.label })] }, step.label))) }), progress !== undefined ? (_jsx(Progress, { value: progress, className: "h-1.5", "aria-label": "Extraction progress" })) : null, _jsxs("div", { className: "flex items-center gap-2", children: [_jsxs(Button, { size: "sm", className: "flex-1", disabled: approveDisabled, onClick: onApprove, children: [_jsx(Check, { "aria-hidden": true }), approveLabel] }), _jsx(Button, { size: "sm", variant: "outline", className: "flex-1", onClick: onManual, children: manualLabel })] })] }));
}
//# sourceMappingURL=extraction-status-panel.js.map