export type NotificationFactTriple = {
    predicate: string;
    object: string;
    objectIsIri?: boolean;
};
export type NotificationDetailData = {
    claim: string;
    factClass?: string;
    /** Raw status: `"proposed" | "accepted" | "rejected"`. */
    status: string;
    statusLabel: string;
    confidence?: number | null;
    highRisk?: boolean;
    /** The asserted fact (parsed candidate triples). */
    facts: NotificationFactTriple[];
    sourceSystem?: string | null;
    sourceRef?: string | null;
    proposedAt?: string | null;
    proposedBy?: string | null;
    onBehalfOf?: string | null;
    acceptedBy?: string | null;
    result?: string | null;
    /** A detected contradiction with an existing accepted fact. */
    conflict?: {
        reason: string;
        otherValue?: string | null;
    } | null;
};
export type NotificationDetailLabels = {
    back: string;
    fact: string;
    noFacts: string;
    provenance: string;
    sourceSystem: string;
    sourceDocument: string;
    proposedBy: string;
    onBehalfOf: string;
    proposedAt: string;
    confidence: string;
    decision: string;
    awaiting: string;
    highRisk: string;
    accept: string;
    reject: string;
    status: string;
    decidedBy: string;
    result: string;
    conflictTitle: string;
    conflictExisting: string;
    keepThis: string;
    keepOther: string;
    clarifyHint: string;
    clarifyPlaceholder: string;
    clarifySend: string;
    rejectedAsk: string;
    correctPlaceholder: string;
    correctSend: string;
    correctSkip: string;
    suggestionsTitle: string;
    suggestionsLoading: string;
};
/**
 * NotificationDetail — presentational provenance/lineage view for one personal-KG
 * proposal: the asserted fact, its source document + system, confidence,
 * who/when/via, and the decision (Accept/Reject when pending, decided-by/result
 * otherwise). App-agnostic: navigation + decisions arrive via callbacks.
 */
export declare function NotificationDetail({ data, labels, onBack, onAccept, onReject, onKeepThis, onKeepOther, onClarify, onCorrect, onOpenSource, suggestions, suggestionsLoading, busy, className, }: {
    data: NotificationDetailData;
    labels?: Partial<NotificationDetailLabels>;
    onBack?: () => void;
    onAccept?: () => void;
    /** Reject the fact. The component then shows a correction box (see onCorrect). */
    onReject?: () => void;
    /** Conflict: keep the new fact (and retire the conflicting one). */
    onKeepThis?: () => void;
    /** Conflict: keep the existing fact (reject this new one). */
    onKeepOther?: () => void;
    /** Conflict: submit free-text clarification to be re-processed. */
    onClarify?: (text: string) => void;
    /** After a reject: submit a free-text correction to re-ingest (empty = skip). */
    onCorrect?: (text: string) => void;
    /** Open the source document (sourceRef) — e.g. show the original observation. */
    onOpenSource?: (ref: string) => void;
    /** LLM-suggested correct interpretations, shown after a reject; click to use. */
    suggestions?: string[];
    suggestionsLoading?: boolean;
    busy?: boolean;
    className?: string;
}): import("react").JSX.Element;
//# sourceMappingURL=notification-detail.d.ts.map