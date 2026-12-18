/** C007 StatusBadge — kleine statuslabels (LIVE/critical/notional/…) — ref 002/011/021/027/030 */
import * as React from "react";
import { type VariantProps } from "class-variance-authority";
declare const statusBadgeVariants: (props?: ({
    variant?: "success" | "warning" | "pending" | "info" | "critical" | "neutral" | "live" | "notional" | null | undefined;
    size?: "sm" | "md" | "lg" | null | undefined;
    shape?: "badge" | "pill" | null | undefined;
    textCase?: "normal" | "uppercase" | null | undefined;
} & import("class-variance-authority/types").ClassProp) | undefined) => string;
export type StatusBadgeVariant = NonNullable<VariantProps<typeof statusBadgeVariants>["variant"]>;
export type StatusBadgeSize = NonNullable<VariantProps<typeof statusBadgeVariants>["size"]>;
export type StatusBadgeShape = NonNullable<VariantProps<typeof statusBadgeVariants>["shape"]>;
export type StatusBadgeTextCase = NonNullable<VariantProps<typeof statusBadgeVariants>["textCase"]>;
export type StatusBadgeProps = React.ComponentProps<"span"> & VariantProps<typeof statusBadgeVariants> & {
    /** Toon een statusdot; bij `live` standaard aan (pulserend). */
    pulse?: boolean;
    /** Kondig statuswijzigingen beleefd aan voor screenreaders. */
    announce?: boolean;
    icon?: React.ReactNode;
};
export declare function StatusBadge({ className, variant, size, shape, textCase, pulse, announce, icon, children, ...props }: StatusBadgeProps): React.JSX.Element;
export {};
//# sourceMappingURL=status-badge.d.ts.map