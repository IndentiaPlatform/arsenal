import { type OpsTone } from "./tones.js";
export type ChecklistItem = {
    label: string;
    done?: boolean;
};
export type ActionTaskCardProps = {
    title: string;
    subtitle?: string;
    /** 0–100 met percentage-label. */
    progress?: number;
    checklist?: ChecklistItem[];
    status?: {
        label: string;
        tone?: OpsTone;
    };
    /** Doelsysteem-chip, bv. `"SAP ECC"` (ref 002). */
    targetSystem?: string;
    onClick?: () => void;
    className?: string;
};
/**
 * C015 ActionTaskCard — uitvoerkaart voor een actie/taak/subproces met
 * voortgang, checklist, statusbadge en target-system-chip. Ref 002
 * (ShipOS AIP workflow processor taken), 050 (FBA stage-kaart).
 */
export declare function ActionTaskCard({ title, subtitle, progress, checklist, status, targetSystem, onClick, className, }: ActionTaskCardProps): import("react").JSX.Element;
//# sourceMappingURL=action-task-card.d.ts.map