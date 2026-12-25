import * as React from "react";
export type BlueprintCard = {
    id: string;
    label: string;
    /** Individuele kaart-highlight binnen een lane. */
    highlight?: boolean;
};
export type BlueprintSwimlane = {
    id: string;
    /** Lanekop, bv. "FUND", "MANAGE", "CONSERVE". */
    title: string;
    cards: BlueprintCard[];
};
export type CapabilityBlueprintMatrixProps = {
    swimlanes: BlueprintSwimlane[];
    /** Lane-id die als geheel uitgelicht wordt (bv. het Data Management-blok). */
    highlightedLaneId?: string;
    /** Integratiestrook onderaan als chips, bv. ["SAP", "EDAPT", "MIDAS"]. */
    integrations?: string[];
    integrationsTitle?: string;
    onCardClick?: (laneId: string, cardId: string) => void;
    className?: string;
};
/**
 * C053 CapabilityBlueprintMatrix (v1-minimaal) — dichte capability-matrix met
 * swimlanes vol proceskaarten, één uitgelicht gebied en een integratiestrook
 * onderaan, naar het FPAC business blueprint-wandbeeld (lanes FUND / MANAGE /
 * CONSERVE / RECOVER / CONNECT met uitgelicht "Data Management"-blok;
 * ref screenshot 043).
 */
export declare function CapabilityBlueprintMatrix({ swimlanes, highlightedLaneId, integrations, integrationsTitle, onCardClick, className, }: CapabilityBlueprintMatrixProps): React.JSX.Element;
//# sourceMappingURL=capability-blueprint-matrix.d.ts.map