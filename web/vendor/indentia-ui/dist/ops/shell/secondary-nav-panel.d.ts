import * as React from "react";
export type SecondaryNavItem = {
    id: string;
    label: string;
    icon?: React.ReactNode;
    count?: number;
    /** Groene LIVE-pulse of amber STALE-indicator (Hertz-modulelijst). */
    liveStatus?: "live" | "stale";
    /** Bv. "Last update: < 1 minute ago". */
    subtitle?: string;
    /** 1 niveau nesting (NSCALE ontology-trees); parent wordt collapsible. */
    children?: SecondaryNavItem[];
};
export type SecondaryNavSection = {
    id?: string;
    /** Uppercase sectiekop, bv. "INTELLIGENCE", "ONTOLOGY", "AI FLEET". */
    title: string;
    /** Meta naast de kop, bv. "3 ACTIVE · 11 TASKS". */
    meta?: string;
    items: SecondaryNavItem[];
};
export type SecondaryNavPanelProps = {
    sections: SecondaryNavSection[];
    activeId?: string;
    onSelect?: (id: string) => void;
    /** Groepen (items met children) die initieel open staan. */
    defaultExpandedIds?: string[];
    className?: string;
};
export declare function SecondaryNavPanel({ sections, activeId, onSelect, defaultExpandedIds, className, }: SecondaryNavPanelProps): React.JSX.Element;
//# sourceMappingURL=secondary-nav-panel.d.ts.map