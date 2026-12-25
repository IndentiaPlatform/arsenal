import * as React from "react";
export type SourceChipIcon = "star" | "doc" | "cycle";
export type SourceChipTone = "neutral" | "primary" | "destructive";
export type SourceChipProps = {
    /** Icoonvariant: ster (gold source), document of cyclus. */
    icon: SourceChipIcon;
    label: string;
    tone?: SourceChipTone;
    className?: string;
};
/**
 * C052-deel SourceChip — klein afgerond ontology-source chipje (ster/doc/
 * cyclus-icoon + label) zoals de "★PGT14 / 📄PGT14 / 🔄PGT14"-chips in de
 * PartsIQ-resultatentabel (ref screenshot 039, kolom "Ontology Sources").
 */
export declare function SourceChip({ icon, label, tone, className }: SourceChipProps): React.JSX.Element;
//# sourceMappingURL=source-chip.d.ts.map