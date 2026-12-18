"use client";
import { jsx as _jsx } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
export function MasonryGrid({ children, className }) {
    return (_jsx("div", { className: cn("columns-1 gap-4 sm:columns-2 lg:columns-3 xl:columns-4", "[&>*]:mb-4 [&>*]:break-inside-avoid", className), children: children }));
}
//# sourceMappingURL=masonry-grid.js.map