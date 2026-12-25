import * as React from "react";
export type AgentThinkingSection = {
    id: string;
    /** Sectiekop, bv. "BOM Changes" of "Affected POs". */
    title: string;
    content: React.ReactNode;
};
export type AgentThinkingPanelProps = {
    /** Titel van het gedetecteerde event, bv. "BOM Update Detected". */
    title: string;
    /** Subtitle-chips, bv. ["Rev 5 → Rev 6", "Helios-02 · Cluster A"]. */
    chips?: string[];
    sections?: AgentThinkingSection[];
    /** Toon skeleton-placeholders i.p.v. sectie-inhoud. */
    loading?: boolean;
    /** Werkindicator rechtsboven, bv. "Comparing Rev 5 → Rev 6". */
    workingLabel?: string;
    /** Tag in de kop; default "AGENT THINKING". */
    tag?: string;
    className?: string;
};
/**
 * C017 AgentThinkingPanel — rechterpaneel met agent-redenering: detected
 * event, subtitle-chips en secties. Ref screenshots 006/015/027/029
 * (NSCALE "⚡ AGENT THINKING · BOM Update Detected · Rev 5 → Rev 6 ·
 * Helios-02 · Cluster A", secties "BOM Changes"/"Affected POs").
 */
export declare function AgentThinkingPanel({ title, chips, sections, loading, workingLabel, tag, className, }: AgentThinkingPanelProps): React.JSX.Element;
//# sourceMappingURL=agent-thinking-panel.d.ts.map