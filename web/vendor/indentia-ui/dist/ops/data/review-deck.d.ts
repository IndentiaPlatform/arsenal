import { type TagChipRowTag } from "./tag-chip.js";
/**
 * ReviewDeck — Memex "Clear my Mind" serendipity review-flow als herbruikbare
 * sessie-component (mymind-stijl). Eén kaart tegelijk: bewaren (→ / swipe
 * rechts) of loslaten (← / swipe links), met progressbalk, optioneel asynchroon
 * insight-paneel (samenvatting + keep/discard-advies) en een glow op de
 * actieknop die bij het advies past. Presentational: data + beslissingen via
 * props/callbacks, geen network. Gestures via SwipeCard; knoppen en
 * pijltjestoetsen krijgen dezelfde fly-out.
 */
export type ReviewDecision = "keep" | "discard";
export interface ReviewDeckCard {
    id: string;
    title: string;
    /** Mono-kicker boven de titel, bijv. het domein of "notitie". */
    kicker?: string;
    blurb?: string;
    note?: string;
    tags?: TagChipRowTag[];
    /** Footerlabel, bijv. "bewaard in juli 2026". */
    savedLabel?: string;
    /** "Open origineel"-doel (nieuw tabblad). */
    url?: string;
    /** Monogram-letter in de tegel; afgeleid van kicker/titel als weggelaten. */
    monogram?: string;
    /** Host-palet voor de monogram-tegel; default primary-tokens. */
    accent?: {
        bg: string;
        fg: string;
    };
}
export interface ReviewDeckInsight {
    summary?: string | null;
    summaryStatus?: "loading" | "ready" | "unavailable";
    advice?: {
        action: ReviewDecision;
        reason: string;
    } | null;
    adviceStatus?: "loading" | "ready" | "unavailable";
}
export interface ReviewDeckLabels {
    keep: string;
    discard: string;
    hint: string;
    summaryHeading: string;
    adviceHeading: string;
    openOriginal: string;
    summaryUnavailable: string;
    adviceUnavailable: string;
    suggestedTitle: string;
}
export interface ReviewDeckProps {
    cards: ReviewDeckCard[];
    /** Beslissing over de bovenste kaart (swipe, knop of pijltjestoets). */
    onDecide: (card: ReviewDeckCard, decision: ReviewDecision) => void;
    /** Insight voor de bóvenste kaart; laad hem via onTopCardChange. */
    insight?: ReviewDeckInsight | null;
    onTopCardChange?: (card: ReviewDeckCard) => void;
    /** Eén keer wanneer de laatste kaart beslist is. */
    onFinished?: (stats: {
        kept: number;
        discarded: number;
    }) => void;
    /** Pijltjestoetsen ← / → activeren; default true. */
    keyboard?: boolean;
    /** Insight-paneel tonen; default true. */
    showInsight?: boolean;
    /** Dashboard/widget-dichtheid (kleinere kaart, geen hint-regel). */
    compact?: boolean;
    labels?: Partial<ReviewDeckLabels>;
    className?: string;
}
export declare function ReviewDeck({ cards, onDecide, insight, onTopCardChange, onFinished, keyboard, showInsight, compact, labels: labelOverrides, className, }: ReviewDeckProps): import("react").JSX.Element | null;
//# sourceMappingURL=review-deck.d.ts.map