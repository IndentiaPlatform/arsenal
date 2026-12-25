import { type ReactNode } from "react";
export interface NavListCardItem {
    id: string;
    label: string;
    href: string;
    description?: string;
    icon?: ReactNode;
    meta?: ReactNode;
}
export interface NavListCardProps {
    title: string;
    items: NavListCardItem[];
    className?: string;
    renderLink?: (item: NavListCardItem, props: {
        className: string;
        children: ReactNode;
    }) => ReactNode;
}
export declare function NavListCard({ title, items, className, renderLink }: NavListCardProps): import("react").JSX.Element;
//# sourceMappingURL=nav-list-card.d.ts.map