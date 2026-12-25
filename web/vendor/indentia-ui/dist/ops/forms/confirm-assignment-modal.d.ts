import * as React from "react";
export type AssignmentAssignee = {
    name: string;
    /** Rol-badge rechtsboven, bv. "Technician". */
    role?: string;
    avatarUrl?: string;
    initials?: string;
};
export type AssignmentEvidenceItem = {
    /** Waarde, bv. "1h 48m" of "6". */
    value: string;
    /** Onderschrift, bv. "estimated" of "total jobs". */
    label: string;
};
export type AssignmentRecommendationSection = {
    /** Uppercase kop, bv. "WHO", "URGENCY", "APPROACH". */
    label: string;
    text: string;
};
export type ConfirmAssignmentModalProps = {
    open: boolean;
    onOpenChange?: (open: boolean) => void;
    title?: string;
    assignee: AssignmentAssignee;
    /** Tijdvenster, bv. "10 AM – 11:48 AM". */
    timeWindow?: string;
    /** Duur, bv. "1h 48m". */
    duration?: string;
    /** Bewijs/historiek-statistieken, bv. tech history. */
    evidence?: AssignmentEvidenceItem[];
    evidenceTitle?: string;
    /** AI-aanbevelingssecties (WHO/URGENCY/APPROACH). */
    recommendation?: AssignmentRecommendationSection[];
    recommendationTitle?: string;
    confirmLabel?: string;
    cancelLabel?: string;
    onConfirm?: () => void;
    onCancel?: () => void;
    className?: string;
};
/**
 * C029 ConfirmAssignmentModal — bevestigingsdialoog voor een technician/agent-
 * toewijzing: assignee-kop met avatar en rol, tijdvenster + duur, tech-history
 * bewijsstatistieken en een AI-recommendation-blok met WHO/URGENCY/APPROACH,
 * naar de Unlimited Service Group dispatch "Confirm Assignment" voor Marcus R.
 * (ref screenshot 042).
 */
export declare function ConfirmAssignmentModal({ open, onOpenChange, title, assignee, timeWindow, duration, evidence, evidenceTitle, recommendation, recommendationTitle, confirmLabel, cancelLabel, onConfirm, onCancel, className, }: ConfirmAssignmentModalProps): React.JSX.Element;
//# sourceMappingURL=confirm-assignment-modal.d.ts.map