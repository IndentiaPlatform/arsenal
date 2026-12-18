import * as React from "react";
export type BreadcrumbSegment = {
    id?: string;
    label: string;
    href?: string;
    onClick?: () => void;
};
export type BreadcrumbBarProps = {
    /** Padsegmenten; het laatste segment is de huidige pagina. */
    segments: BreadcrumbSegment[];
    onBack?: () => void;
    backLabel?: string;
    favorite?: boolean;
    onFavoriteToggle?: (next: boolean) => void;
    /** Versie-chip, bv. "v2.4" of "Rev 06". */
    version?: string;
    /** Slot voor een branch-picker (select/dropdown). */
    branchPicker?: React.ReactNode;
    className?: string;
};
export declare function BreadcrumbBar({ segments, onBack, backLabel, favorite, onFavoriteToggle, version, branchPicker, className, }: BreadcrumbBarProps): React.JSX.Element;
//# sourceMappingURL=breadcrumb-bar.d.ts.map