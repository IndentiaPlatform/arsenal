import * as React from "react";
export type RecommendationSeverity = "info" | "medium" | "high" | "critical";
export type RecommendationAction = {
    label: string;
    onAction: () => void;
    tone?: "default" | "outline" | "destructive" | "secondary" | "ghost";
};
export type RecommendationItem = {
    id: string;
    /** Uppercase kop, bv. "CONVERSION — HIGH IMPACT". */
    header: string;
    severity: RecommendationSeverity;
    /** Bevinding (in de referentie-UI in kleinkapitaal/uppercase). */
    finding: string;
    /** Aanbevolen actie in lopende tekst. */
    recommendation: string;
    /** Optionele bewijsregels onder de aanbeveling. */
    evidence?: string[];
    actions?: RecommendationAction[];
};
export type RecommendationMode = "manual" | "automated";
export type RecommendationPanelProps = {
    items: RecommendationItem[];
    /** Optionele paneltitel, bv. "AI.R TAKEAWAYS". */
    title?: string;
    /** Manual/Automated remediation-toggle (ref 036); render alleen met onModeChange. */
    mode?: RecommendationMode;
    onModeChange?: (mode: RecommendationMode) => void;
    className?: string;
};
/**
 * C048 RecommendationPanel — AI-aanbevelingskaarten met severity-rand en
 * finding → recommendation. Ref screenshots 028 (Broker OS "AI.R TAKEAWAYS":
 * "CONVERSION — HIGH IMPACT" met uppercase finding + aanbeveling) en
 * 036/042 (Security Forge remediation met Manual/Automated-toggle).
 */
export declare function RecommendationPanel({ items, title, mode, onModeChange, className, }: RecommendationPanelProps): React.JSX.Element;
//# sourceMappingURL=recommendation-panel.d.ts.map