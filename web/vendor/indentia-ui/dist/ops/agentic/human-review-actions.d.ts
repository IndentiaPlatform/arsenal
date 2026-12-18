import * as React from "react";
export type ReviewActionTone = "default" | "destructive" | "outline" | "secondary" | "ghost";
export type ReviewAction = {
    label: string;
    onAction: () => void;
    tone?: ReviewActionTone;
    icon?: React.ReactNode;
    disabled?: boolean;
};
export type HumanReviewActionsProps = {
    /** Primaire actie, bv. "✓ Confirm Finding". */
    primaryAction: ReviewAction;
    /** Secundaire actie, bv. "✕ Dismiss". */
    secondaryAction?: ReviewAction;
    /** Statusbadge, bv. "Pending Review". */
    status?: string;
    statusTone?: "default" | "secondary" | "destructive" | "outline";
    /** Tooltip-uitleg op gedisablede knoppen. */
    disabledReason?: string;
    className?: string;
};
/**
 * C020 HumanReviewActions — confirm/dismiss/approve-knoppenrij voor
 * human-in-the-loop review. Ref screenshots 032/033/034/036/053
 * (Security Forge: "✕ Dismiss" outline + "✓ Confirm Finding" filled,
 * statusbadge "Pending Review").
 */
export declare function HumanReviewActions({ primaryAction, secondaryAction, status, statusTone, disabledReason, className, }: HumanReviewActionsProps): React.JSX.Element;
//# sourceMappingURL=human-review-actions.d.ts.map