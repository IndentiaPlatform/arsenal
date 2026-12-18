import { type ReactNode } from "react";
export interface RecentActivityItem {
    id: string;
    title: string;
    description: ReactNode;
    icon?: ReactNode;
    timestamp?: {
        dateTime: string;
        label: string;
    };
}
export interface RecentActivityProps {
    title: string;
    items: RecentActivityItem[];
    emptyMessage: string;
    className?: string;
}
export declare function RecentActivity({ title, items, emptyMessage, className }: RecentActivityProps): import("react").JSX.Element;
//# sourceMappingURL=recent-activity.d.ts.map