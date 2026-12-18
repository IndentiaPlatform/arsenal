"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import * as React from "react";
import { ArrowLeft, ArrowRight, Check } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Button } from "../../primitives/button.js";
/**
 * C030 FormWizard — multi-step intake-formulier met genummerde zijnavigatie
 * (check-states voor afgeronde stappen) en Continue/Back-knoppen, naar de
 * Unlimited Service Group customer intake: Customer → Site Info → Equipment →
 * Service Details → Review (ref screenshot 040).
 */
export function FormWizard({ steps, currentStep, onStepChange, onComplete, continueLabel = "Continue", backLabel = "Back", completeLabel = "Complete", className, }) {
    const [internalStep, setInternalStep] = React.useState(0);
    const active = currentStep ?? internalStep;
    const step = steps[active];
    const isLast = active === steps.length - 1;
    const goTo = (index) => {
        if (index < 0 || index >= steps.length)
            return;
        if (currentStep === undefined)
            setInternalStep(index);
        onStepChange?.(index);
    };
    const handleContinue = () => {
        if (isLast)
            onComplete?.();
        else
            goTo(active + 1);
    };
    if (!step)
        return null;
    return (_jsxs("div", { className: cn("flex gap-6", className), children: [_jsxs("div", { className: "min-w-0 flex-1 rounded-md border border-border bg-card", children: [_jsxs("header", { className: "border-b border-border px-4 py-3", children: [_jsx("h2", { className: "text-sm font-semibold text-foreground", children: step.title }), step.description ? (_jsx("p", { className: "mt-0.5 text-xs text-muted-foreground", children: step.description })) : null] }), _jsx("div", { className: "px-4 py-4", children: step.content }), _jsxs("footer", { className: "flex items-center justify-between border-t border-border px-4 py-3", children: [_jsxs(Button, { variant: "ghost", size: "sm", onClick: () => goTo(active - 1), disabled: active === 0, children: [_jsx(ArrowLeft, { "aria-hidden": true }), backLabel] }), _jsxs(Button, { size: "sm", onClick: handleContinue, disabled: step.valid === false, children: [isLast ? completeLabel : continueLabel, _jsx(ArrowRight, { "aria-hidden": true })] })] })] }), _jsx("nav", { "aria-label": "Wizard steps", className: "w-44 shrink-0", children: _jsx("ol", { className: "flex flex-col gap-1", children: steps.map((s, index) => {
                        const done = index < active;
                        const current = index === active;
                        return (_jsx("li", { children: _jsxs("button", { type: "button", "aria-current": current ? "step" : undefined, onClick: () => goTo(index), className: cn("flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors hover:bg-accent/50", current ? "font-semibold text-foreground" : "text-muted-foreground"), children: [_jsx("span", { className: cn("flex size-5 shrink-0 items-center justify-center rounded-full border text-[10px]", current && "border-primary bg-primary text-primary-foreground", done && "border-primary text-primary", !current && !done && "border-border"), children: done ? _jsx(Check, { className: "size-3", "aria-hidden": true }) : index + 1 }), _jsx("span", { className: "truncate", children: s.title })] }) }, s.id));
                    }) }) })] }));
}
//# sourceMappingURL=form-wizard.js.map