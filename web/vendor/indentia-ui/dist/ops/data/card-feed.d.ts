import type { ReactNode } from "react";
import { type OpsTone } from "./tones.js";
export type CardFeedSeverity = "info" | "warning" | "critical" | "success";
export type CardFeedTag = {
    label: string;
    /** Klein icoon vóór het label (auto, persoon, sleutel, …). */
    icon?: ReactNode;
    tone?: OpsTone;
    /** Monospace voor identifiers (VIN's, WO-nummers); default true. */
    mono?: boolean;
};
export type CardFeedItem = {
    id: string;
    /** Categorie-icoon links (wrench, car, sparkles, fuel — ref 010). */
    icon?: ReactNode;
    iconTone?: OpsTone;
    title: string;
    /** Statusregel onder de titel, bv. `"Ready · 12.5 gal"`. */
    status?: string;
    description?: string;
    /** Identifier-chips: VIN's, persoon-id's, WO-nummers. */
    tags?: CardFeedTag[];
    badges?: {
        label: string;
        tone?: OpsTone;
    }[];
    /** Timer of relatieve tijd rechts, bv. `"26s"` of `"8s ago"`. */
    timestamp?: string;
    /** Bepaalt de linker accentrand. */
    severity?: CardFeedSeverity;
    /** Ribbon boven de kaart, bv. `"URGENT ACTION REQUIRED"` (ref 011). */
    urgentLabel?: string;
};
export type CardFeedProps = {
    items: CardFeedItem[];
    selectedId?: string;
    onSelect?: (id: string) => void;
    /** Optionele feed-kop, bv. `"Fleet-Wide Events"`. */
    title?: string;
    className?: string;
};
/**
 * C024 CardFeed — verticale event/work-order-feed met categorie-iconen,
 * severity-accentrand, identifier-chips, timers en urgent-ribbon.
 * Ref 010/011/012/018 (Hertz Fleet-Wide Events), 041 (USG work orders).
 */
export declare function CardFeed({ items, selectedId, onSelect, title, className }: CardFeedProps): import("react").JSX.Element;
//# sourceMappingURL=card-feed.d.ts.map