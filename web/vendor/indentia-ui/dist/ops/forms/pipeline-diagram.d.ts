import * as React from "react";
export type PipelineStageKind = "source" | "agent" | "gate" | "output";
export type PipelineDiagramAgent = {
    name: string;
};
export type PipelineDiagramStage = {
    id: string;
    title: string;
    kind: PipelineStageKind;
    /** Agents binnen de stage (bv. de drie triage-agents). */
    agents?: PipelineDiagramAgent[];
    /** Uitvoeringsmodus/omschrijving, bv. "Sequential" of "Parallel". */
    description?: string;
};
export type PipelineDiagramProps = {
    stages: PipelineDiagramStage[];
    selectedStageId?: string;
    onSelect?: (id: string) => void;
    /** Slot voor een "+ Add Stage"-actie achter de laatste stage. */
    addStageSlot?: React.ReactNode;
    /** Start-zoom (CSS scale), default 1. */
    initialZoom?: number;
    className?: string;
};
/**
 * C047 PipelineDiagram — horizontaal stagediagram met pijlconnectoren,
 * genummerde stagekaarten met agents, selectie en zoomknoppen (CSS-scale),
 * naar de Security Forge pipeline-detail "Containerized Application Security
 * Review": Attack Surface → Container Escape → Triage (PARALLEL, 3 agents) →
 * Report → + Add Stage (ref screenshot 031).
 */
export declare function PipelineDiagram({ stages, selectedStageId, onSelect, addStageSlot, initialZoom, className, }: PipelineDiagramProps): React.JSX.Element;
//# sourceMappingURL=pipeline-diagram.d.ts.map