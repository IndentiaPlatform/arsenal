import * as React from "react";
export type PipelineStageCount = {
    /** Bv. "stages" of "agents". */
    label: string;
    count: number;
};
export type PipelineCardTone = "neutral" | "primary";
export type PipelineCard = {
    id: string;
    title: string;
    description?: string;
    /** Bv. [{label:"stages",count:3},{label:"agents",count:8}]. */
    stageCounts: PipelineStageCount[];
    /** Bv. "5/23/2026". */
    updatedAt?: string;
    /** Bv. "0 Runs". */
    runsLabel?: string;
    tone?: PipelineCardTone;
};
export type PipelineSortOption = {
    id: string;
    label: string;
};
export type PipelineCardGridProps = {
    cards: PipelineCard[];
    searchValue?: string;
    onSearchChange?: (value: string) => void;
    searchPlaceholder?: string;
    sortOptions?: PipelineSortOption[];
    sortValue?: string;
    onSortChange?: (id: string) => void;
    /** Resultaat-teller; default cards.length. */
    resultCount?: number;
    /** "New pipeline"-CTA. */
    newLabel?: string;
    onNew?: () => void;
    onOpen?: (id: string) => void;
    className?: string;
};
/**
 * C046 PipelineCardGrid — cataloguraster van pipeline-kaarten met zoek- en
 * sorteerbalk, resultaat-teller en "New Pipeline"-CTA, naar de Security Forge
 * pipelinecatalogus ("AI & LLM System Security — 4 stages, 13 agents — 0 Runs
 * — 5/23/2026", 18 results, Sort: Name/Stages/Runs/Modified;
 * ref screenshot 030).
 */
export declare function PipelineCardGrid({ cards, searchValue, onSearchChange, searchPlaceholder, sortOptions, sortValue, onSortChange, resultCount, newLabel, onNew, onOpen, className, }: PipelineCardGridProps): React.JSX.Element;
//# sourceMappingURL=pipeline-card-grid.d.ts.map