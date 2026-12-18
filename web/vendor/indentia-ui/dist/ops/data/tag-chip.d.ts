import type { ReactNode } from "react";
import { type OpsTone } from "./tones.js";
/**
 * Prominent, colour-coded tag chip (Memex bookmark tags, mymind/karakeep style).
 * Either pass a theme `tone`, an explicit per-tag `color` (hex, wins), or let it
 * derive a stable tone from the label. Optionally clickable + removable.
 */
export interface TagChipProps {
    label: string;
    tone?: OpsTone;
    /** Per-tag hex colour; overrides `tone`. */
    color?: string;
    onClick?: () => void;
    onRemove?: () => void;
    icon?: ReactNode;
    className?: string;
}
/** Deterministic tone for an untyped tag so colours stay stable across renders. */
export declare function toneForLabel(label: string): OpsTone;
export declare function TagChip({ label, tone, color, onClick, onRemove, icon, className, }: TagChipProps): import("react").JSX.Element;
export interface TagChipRowTag {
    id?: string;
    name: string;
    color?: string;
}
export interface TagChipRowProps {
    tags: TagChipRowTag[];
    /** Show at most N chips, then a "+k" overflow indicator. */
    max?: number;
    onTagClick?: (tag: TagChipRowTag) => void;
    className?: string;
}
export declare function TagChipRow({ tags, max, onTagClick, className, }: TagChipRowProps): import("react").JSX.Element | null;
//# sourceMappingURL=tag-chip.d.ts.map