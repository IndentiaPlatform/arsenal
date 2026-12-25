import type { ReactNode } from "react";
/**
 * Data-agnostic CSS-columns masonry (visual card grid — mymind/karakeep style).
 * Children flow top-to-bottom per column; each child avoids breaking across
 * columns. Override the responsive column count via `className`.
 */
export interface MasonryGridProps {
    children: ReactNode;
    className?: string;
}
export declare function MasonryGrid({ children, className }: MasonryGridProps): import("react").JSX.Element;
//# sourceMappingURL=masonry-grid.d.ts.map