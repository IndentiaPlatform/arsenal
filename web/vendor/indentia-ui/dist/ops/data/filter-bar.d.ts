import type { ReactNode } from "react";
export type FilterOption = {
    value: string;
    label: string;
};
export type FilterDef = {
    id: string;
    label: string;
    options: FilterOption[];
    /** Actieve waarde; `undefined` = niet gefilterd (toont label als placeholder). */
    value?: string;
};
export type FilterBarProps = {
    searchValue?: string;
    onSearchChange?: (value: string) => void;
    searchPlaceholder?: string;
    filters?: FilterDef[];
    /** `value === undefined` betekent: filter gewist. */
    onFilterChange?: (id: string, value: string | undefined) => void;
    onClearAll?: () => void;
    /** Slot rechts, bv. een list/map view-toggle (ref 045/048). */
    viewToggle?: ReactNode;
    className?: string;
};
/**
 * C023 FilterBar — zoekveld + dropdown-filters + actieve filter-chips +
 * clear-all + view-toggle-slot. Ref 008/039/045/055 (PartsIQ search,
 * Field Navigator county/crop-filters, USDA crop/year).
 */
export declare function FilterBar({ searchValue, onSearchChange, searchPlaceholder, filters, onFilterChange, onClearAll, viewToggle, className, }: FilterBarProps): import("react").JSX.Element;
//# sourceMappingURL=filter-bar.d.ts.map