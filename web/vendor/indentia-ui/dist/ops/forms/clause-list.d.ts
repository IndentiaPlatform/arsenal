import * as React from "react";
export type ClauseStatus = "approved" | "proposed" | "flagged";
export type ClauseItem = {
    id: string;
    /** Titel, bv. "#2 Excuse Rights". */
    title: string;
    status: ClauseStatus;
    /** Korte samenvatting van de clausule. */
    summary?: string;
    /** Voorgestelde tekst (proposed language). */
    language?: string;
};
export type ClauseListProps = {
    clauses: ClauseItem[];
    selectedId?: string;
    onSelect?: (id: string) => void;
    /** Kop boven de lijst, bv. "Clauses". */
    title?: string;
    /** Slot voor een add-clause actie ("+ Add Language"). */
    addAction?: React.ReactNode;
    className?: string;
};
/**
 * C051 ClauseList — juridische clausulelijst met approved/proposed/flagged
 * statussen en optionele proposed language per clausule, naar de K&E Fund
 * Formation Engine side-letter ("Clauses (10)": LPAC Notice, Excuse Rights,
 * Tax Opinion Requirement, …; "1 selected as proposed language";
 * ref screenshot 038).
 */
export declare function ClauseList({ clauses, selectedId, onSelect, title, addAction, className, }: ClauseListProps): React.JSX.Element;
//# sourceMappingURL=clause-list.d.ts.map