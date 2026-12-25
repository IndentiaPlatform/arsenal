import type { ReactNode } from "react";
export interface PageHeadingProps {
    title: string;
    description?: ReactNode;
    icon?: ReactNode;
    actions?: ReactNode;
    className?: string;
}
/** Consistent title and action hierarchy for operational screens. */
export declare function PageHeading({ title, description, icon, actions, className }: PageHeadingProps): import("react").JSX.Element;
//# sourceMappingURL=page-heading.d.ts.map