import * as React from "react";
export type AssistantSummaryProps = {
    /** Naam van de assistent in de avatar-cirkel, bv. "AI.R". */
    assistantName: string;
    /** Samenvattingstekst (mag afgekapt zijn tijdens generatie). */
    text: string;
    /** Streaming-look: pulserende caret achter de tekst, geen footer. */
    generating?: boolean;
    /** Reeds geformatteerde datum, bv. "6/1/2026". */
    generatedAt?: string;
    onRefresh?: () => void;
    /** Optionele confidence 0–100. */
    confidence?: number;
    className?: string;
};
/**
 * C019 AssistantSummary — gegenereerde samenvatting in een dashboard.
 * Ref screenshots 028/029 (Broker OS: "AI.R"-avatar, lopende tekst
 * "The most impactful finding is tha…", "Generated 6/1/2026" + refresh).
 */
export declare function AssistantSummary({ assistantName, text, generating, generatedAt, onRefresh, confidence, className, }: AssistantSummaryProps): React.JSX.Element;
//# sourceMappingURL=assistant-summary.d.ts.map