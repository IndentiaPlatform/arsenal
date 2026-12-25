import * as React from "react";
export type LoadingStateVariant = "spinner" | "skeleton" | "progress" | "tool-call";
export type LoadingStateProps = {
    variant?: LoadingStateVariant;
    /** Hoofdboodschap, bv. "Calling tool…". */
    message?: string;
    /** Secundaire regel onder de boodschap. */
    submessage?: string;
    /** Voortgang 0–100 (alleen variant "progress"). */
    progress?: number;
    /** Aantal skeleton-regels (alleen variant "skeleton"). */
    lines?: number;
    /**
     * Blokkerende overlay over de dichtstbijzijnde `relative` ancestor
     * (absolute inset-0 + backdrop).
     */
    blocking?: boolean;
    className?: string;
};
/**
 * C034 LoadingState — spinner/skeleton/progress/"calling tool"-varianten
 * met boodschap en optionele blokkerende overlay. Ref screenshots
 * 006/034/038/052/053 (NSCALE "Calling tool…", Security Forge runs).
 */
export declare function LoadingState({ variant, message, submessage, progress, lines, blocking, className, }: LoadingStateProps): React.JSX.Element;
//# sourceMappingURL=loading-state.d.ts.map