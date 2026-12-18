import { jsx as _jsx } from "react/jsx-runtime";
/*
 * Vendored from shadcn/ui (https://github.com/shadcn-ui/ui)
 * Source: apps/v4/registry/new-york-v4/ui/skeleton.tsx @ 048313ae
 * License: MIT - Copyright (c) 2023 shadcn
 * Provenance per ADR-200; imports herschreven voor @indentia/ui.
 */
import { cn } from "../lib/utils.js";
function Skeleton({ className, ...props }) {
    return (_jsx("div", { "data-slot": "skeleton", className: cn("bg-accent animate-pulse rounded-md", className), ...props }));
}
export { Skeleton };
//# sourceMappingURL=skeleton.js.map