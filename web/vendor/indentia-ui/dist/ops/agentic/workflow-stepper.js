import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { AlertCircle, Check } from "lucide-react";
import { cn } from "../../lib/utils.js";
const chipByState = {
    pending: "border-border text-muted-foreground",
    active: "border-primary text-primary",
    completed: "border-primary bg-primary text-primary-foreground",
    error: "border-destructive bg-destructive text-white",
};
function StepChip({ index, state }) {
    return (_jsx("span", { className: cn("flex size-6 shrink-0 items-center justify-center rounded border font-mono text-[10px] font-semibold", chipByState[state]), "aria-hidden": true, children: state === "completed" ? (_jsx(Check, { className: "size-3.5" })) : state === "error" ? (_jsx(AlertCircle, { className: "size-3.5" })) : (String(index + 1).padStart(2, "0")) }));
}
function StepHeader({ step }) {
    return (_jsxs("div", { className: "flex flex-wrap items-baseline gap-x-2 gap-y-0.5", children: [_jsx("span", { className: cn("text-[10px] font-semibold uppercase tracking-widest", step.state === "error" ? "text-destructive" : "text-muted-foreground"), children: step.phase }), _jsx("span", { className: cn("text-sm font-medium", step.state === "pending" ? "text-muted-foreground" : "text-foreground"), children: step.title }), step.actor ? (_jsxs("span", { className: "text-[10px] uppercase tracking-wide text-muted-foreground", children: ["\u00B7 ", step.actor] })) : null] }));
}
/**
 * C013 WorkflowStepper — genummerde agent-workflowstappen ("01 DETECT"-stijl).
 * Ref screenshots 001/002/006/040 (NSCALE BOM-agent: stap-chip, fase-tag,
 * cursieve body, ingebedde tool call als children).
 */
export function WorkflowStepper({ steps, orientation = "vertical", className, }) {
    if (orientation === "horizontal") {
        return (_jsx("ol", { className: cn("flex items-start gap-2 overflow-x-auto", className), children: steps.map((step, i) => (_jsxs("li", { "aria-current": step.state === "active" ? "step" : undefined, className: "flex min-w-40 flex-1 items-start gap-2", children: [_jsxs("div", { className: "flex flex-1 flex-col gap-1.5", children: [_jsxs("div", { className: "flex items-center gap-2", children: [_jsx(StepChip, { index: i, state: step.state }), _jsx(StepHeader, { step: step })] }), step.body ? (_jsx("p", { className: "text-xs italic text-muted-foreground", children: step.body })) : null, step.children] }), i < steps.length - 1 ? (_jsx("div", { className: "mt-3 h-px w-6 shrink-0 bg-border", "aria-hidden": true })) : null] }, step.id))) }));
    }
    return (_jsx("ol", { className: cn("flex flex-col", className), children: steps.map((step, i) => (_jsxs("li", { "aria-current": step.state === "active" ? "step" : undefined, className: "flex gap-3", children: [_jsxs("div", { className: "flex flex-col items-center", children: [_jsx(StepChip, { index: i, state: step.state }), i < steps.length - 1 ? (_jsx("div", { className: "my-1 w-px flex-1 bg-border", "aria-hidden": true })) : null] }), _jsxs("div", { className: cn("flex flex-1 flex-col gap-1.5", i < steps.length - 1 && "pb-5"), children: [_jsx(StepHeader, { step: step }), step.body ? (_jsx("p", { className: "text-xs italic text-muted-foreground", children: step.body })) : null, step.children] })] }, step.id))) }));
}
//# sourceMappingURL=workflow-stepper.js.map