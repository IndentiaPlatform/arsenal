import * as React from "react";
export type TopTabItem = {
    id: string;
    label: string;
    badge?: string | number;
    disabled?: boolean;
};
export type TopTabBarProps = {
    tabs: TopTabItem[];
    /** Controlled actieve tab. */
    activeTab: string;
    onTabChange?: (id: string) => void;
    /** "compact-uppercase" = smalle uppercase tabs zoals Broker OS CONVERSION FUNNEL. */
    variant?: "default" | "compact-uppercase";
    className?: string;
};
export declare function TopTabBar({ tabs, activeTab, onTabChange, variant, className, }: TopTabBarProps): React.JSX.Element;
//# sourceMappingURL=top-tab-bar.d.ts.map