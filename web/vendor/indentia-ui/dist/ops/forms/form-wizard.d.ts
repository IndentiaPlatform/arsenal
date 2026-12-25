import * as React from "react";
export type FormWizardStep = {
    id: string;
    title: string;
    description?: string;
    /** Stap-inhoud (render-slot). */
    content: React.ReactNode;
    /** false blokkeert "Continue" op deze stap; default geldig. */
    valid?: boolean;
};
export type FormWizardProps = {
    steps: FormWizardStep[];
    /** Optioneel controlled; ongecontroleerd start op 0. */
    currentStep?: number;
    onStepChange?: (index: number) => void;
    /** Aangeroepen bij "Continue" op de laatste stap. */
    onComplete?: () => void;
    continueLabel?: string;
    backLabel?: string;
    completeLabel?: string;
    className?: string;
};
/**
 * C030 FormWizard — multi-step intake-formulier met genummerde zijnavigatie
 * (check-states voor afgeronde stappen) en Continue/Back-knoppen, naar de
 * Unlimited Service Group customer intake: Customer → Site Info → Equipment →
 * Service Details → Review (ref screenshot 040).
 */
export declare function FormWizard({ steps, currentStep, onStepChange, onComplete, continueLabel, backLabel, completeLabel, className, }: FormWizardProps): React.JSX.Element | null;
//# sourceMappingURL=form-wizard.d.ts.map