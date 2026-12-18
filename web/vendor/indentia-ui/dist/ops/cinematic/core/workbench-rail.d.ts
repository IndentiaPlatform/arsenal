import * as React from "react";
export type WorkbenchRailItem = {
    id: string;
    label: string;
    tooltip?: string;
    icon: React.ReactNode;
    href?: string;
    active?: boolean;
    badge?: number | string;
    dot?: boolean;
    separatorBefore?: boolean;
    pressed?: boolean;
    onClick?: () => void;
    ariaLabel?: string;
};
export type WorkbenchRailBrand = {
    mark: React.ReactNode;
    name: string;
    subtitle?: string;
    ariaLabel?: string;
};
export type WorkbenchRailUser = {
    name: string;
    initials?: string;
    avatar?: React.ReactNode;
    href?: string;
    onClick?: () => void;
    ariaLabel?: string;
};
export type WorkbenchRailItemRenderContext = {
    expanded: boolean;
    className: string;
    dataLabel: string;
    children: React.ReactNode;
};
export type WorkbenchRailToggleRenderContext = {
    expanded: boolean;
    onToggle: () => void;
    className: string;
    dataLabel: string;
    ariaLabel: string;
    children: React.ReactNode;
};
export type WorkbenchRailProps = {
    id?: string;
    ariaLabel: string;
    brand: WorkbenchRailBrand;
    items: readonly WorkbenchRailItem[];
    bottomItems?: readonly WorkbenchRailItem[];
    user?: WorkbenchRailUser;
    expanded?: boolean;
    defaultExpanded?: boolean;
    onExpandedChange?: (expanded: boolean) => void;
    storageKey?: string;
    enableShortcut?: boolean;
    expandLabel?: string;
    collapseLabel?: string;
    renderItem?: (item: WorkbenchRailItem, context: WorkbenchRailItemRenderContext) => React.ReactNode;
    renderToggle?: (context: WorkbenchRailToggleRenderContext) => React.ReactNode;
    className?: string;
};
/**
 * Shared expandable icon rail modeled after Fabrica's `#rail`.
 * Clicking the brand mark, pressing the toggle button, or pressing `[` toggles
 * between collapsed icon-only mode (with hover/focus floating labels) and
 * expanded mode (with inline labels and count pills).
 */
export declare function WorkbenchRail({ id, ariaLabel, brand, items, bottomItems, user, expanded: controlledExpanded, defaultExpanded, onExpandedChange, storageKey, enableShortcut, expandLabel, collapseLabel, renderItem, renderToggle, className, }: WorkbenchRailProps): React.JSX.Element;
//# sourceMappingURL=workbench-rail.d.ts.map