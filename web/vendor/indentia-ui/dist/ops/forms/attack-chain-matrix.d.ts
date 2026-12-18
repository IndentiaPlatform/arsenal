import * as React from "react";
export type AttackChainSeverity = "critical" | "high" | "medium" | "low";
export type AttackChainCard = {
    id: string;
    /** Code, bv. "CWE-798", "CAPEC-126", "T1190". */
    code: string;
    title: string;
    severity?: AttackChainSeverity;
    /** 0–1 confidence. */
    confidence?: number;
};
export type AttackChainColumn = {
    id: string;
    /** Kolomkop, bv. "Weakness", "Attack Pattern", "Technique", "Defense". */
    title: string;
    cards: AttackChainCard[];
};
export type AttackChainLink = {
    fromCardId: string;
    toCardId: string;
};
export type AttackChainMatrixProps = {
    columns: AttackChainColumn[];
    /** Verbindingen tussen kaarten in aangrenzende kolommen. */
    links: AttackChainLink[];
    selectedCardId?: string;
    onSelect?: (id: string) => void;
    className?: string;
};
/**
 * C042 AttackChainMatrix — 4-koloms security-intelligence matrix
 * (Weakness CWE → Attack Pattern CAPEC → Technique MITRE → Defense) met
 * SVG-lijnen tussen gerelateerde kaarten in aangrenzende kolommen en
 * selectie-highlight, naar de Security Forge "Intelligence"-tab: CWE-22/798/321
 * → CAPEC-114/126/191 → T1552.001/T1190/T1078.004 → LocalFilePermissions/
 * DecoyFile/FileAnalysis (ref screenshots 032/033).
 */
export declare function AttackChainMatrix({ columns, links, selectedCardId, onSelect, className, }: AttackChainMatrixProps): React.JSX.Element;
//# sourceMappingURL=attack-chain-matrix.d.ts.map