import * as React from "react";
/** Status van één workflowstap. */
export type WorkflowStepState = "pending" | "active" | "completed" | "error";
export type WorkflowStep = {
    id: string;
    /** Uppercase fase-tag naast het nummer, bv. "DETECT". */
    phase: string;
    /** Titel van de stap, bv. "Detect new BOM revision". */
    title: string;
    /** Optionele beschrijvende bodytekst (cursief in de referentie-UI). */
    body?: string;
    state: WorkflowStepState;
    /** Optioneel actor-label, bv. "Supply Chain Agent". */
    actor?: string;
    /** Slot per stap, bv. voor een ingebedde ToolCallBlock. */
    children?: React.ReactNode;
};
export type WorkflowStepperProps = {
    steps: WorkflowStep[];
    orientation?: "vertical" | "horizontal";
    className?: string;
};
/**
 * C013 WorkflowStepper — genummerde agent-workflowstappen ("01 DETECT"-stijl).
 * Ref screenshots 001/002/006/040 (NSCALE BOM-agent: stap-chip, fase-tag,
 * cursieve body, ingebedde tool call als children).
 */
export declare function WorkflowStepper({ steps, orientation, className, }: WorkflowStepperProps): React.JSX.Element;
//# sourceMappingURL=workflow-stepper.d.ts.map