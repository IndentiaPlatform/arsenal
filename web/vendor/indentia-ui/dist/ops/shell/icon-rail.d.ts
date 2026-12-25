import * as React from "react";
export type IconRailItem = {
    id: string;
    icon: React.ReactNode;
    /** Tooltip + aria-label. */
    label: string;
    badge?: string | number;
};
export type IconRailProps = {
    items: IconRailItem[];
    activeId?: string;
    onSelect?: (id: string) => void;
    /** Items onderaan de rail (settings, help, …). */
    bottomItems?: IconRailItem[];
    /** Vrij slot helemaal onderaan (bv. gebruikersinitalen). */
    footer?: React.ReactNode;
    className?: string;
};
export declare function IconRail({ items, activeId, onSelect, bottomItems, footer, className, }: IconRailProps): React.JSX.Element;
//# sourceMappingURL=icon-rail.d.ts.map