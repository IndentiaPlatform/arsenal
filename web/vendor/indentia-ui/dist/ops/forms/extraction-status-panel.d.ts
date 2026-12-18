import * as React from "react";
export type ExtractionStepStatus = "pending" | "active" | "done" | "error";
export type ExtractionStep = {
    /** Stap-label, bv. "Extracting Document Metadata…". */
    label: string;
    status: ExtractionStepStatus;
};
export type ExtractedField = {
    label: string;
    /** Geëxtraheerde waarde; leeg toont een "—"-placeholder. */
    value?: string;
    /** 0–1 confidence van de extractie. */
    confidence?: number;
};
export type ExtractionStatusPanelProps = {
    steps: ExtractionStep[];
    fields: ExtractedField[];
    /** Totale voortgang 0–100. */
    progress?: number;
    onApprove?: () => void;
    onManual?: () => void;
    approveLabel?: string;
    manualLabel?: string;
    /** Approve uitgeschakeld zolang extractie loopt. */
    approveDisabled?: boolean;
    className?: string;
};
/**
 * C045 ExtractionStatusPanel — OCR/extractie-status met stappen ("Extracting
 * Document Metadata… / Reading uploaded document…"), geëxtraheerde velden
 * (State/County/Farm/Tract) en Approve/Enter Manually-acties in
 * HumanReviewActions-stijl, naar Landmark Vision (ref screenshot 053).
 */
export declare function ExtractionStatusPanel({ steps, fields, progress, onApprove, onManual, approveLabel, manualLabel, approveDisabled, className, }: ExtractionStatusPanelProps): React.JSX.Element;
//# sourceMappingURL=extraction-status-panel.d.ts.map