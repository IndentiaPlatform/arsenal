import type { ReactNode } from "react";
import { type TagChipRowTag } from "./tag-chip.js";
/**
 * Visual bookmark card (mymind + karakeep): banner image or dominant-colour
 * accent, prominent colour-coded tag chips at the top, title + favicon + domain,
 * hover-action slot. App-agnostic — links/data/actions come in via props.
 */
export interface BookmarkCardProps {
    title?: string | null;
    url?: string | null;
    domain?: string | null;
    description?: string | null;
    imageUrl?: string | null;
    faviconUrl?: string | null;
    dominantColor?: string | null;
    tags?: TagChipRowTag[];
    favourite?: boolean;
    selected?: boolean;
    onOpen?: () => void;
    onTagClick?: (tag: TagChipRowTag) => void;
    /** Hover actions (favourite/archive/…), rendered top-right on hover. */
    actions?: ReactNode;
    className?: string;
}
export declare function BookmarkCard({ title, url, domain, description, imageUrl, faviconUrl, dominantColor, tags, favourite, selected, onOpen, onTagClick, actions, className, }: BookmarkCardProps): import("react").JSX.Element;
//# sourceMappingURL=bookmark-card.d.ts.map