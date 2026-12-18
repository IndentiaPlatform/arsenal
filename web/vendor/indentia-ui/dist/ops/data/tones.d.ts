/**
 * Gedeelde tone-mapping voor de ops/data-componenten (C014–C056).
 * Mapt semantische tonen op theme-tokens (chart-1..5 / destructive) — nooit
 * hardcoded kleuren, zodat licht/donker via `.dark`/`[data-iu-theme="dark"]` werkt.
 * Ref screenshots 010/011 (Hertz), 004 (NSCALE), 041 (USG).
 */
export type OpsTone = "teal" | "cyan" | "violet" | "amber" | "red" | "slate";
/** Massieve dot/indicator (status-bolletjes, accenten). */
export declare const toneDotClass: Record<OpsTone, string>;
/** Tekstkleur per tone — on-tint fg-tokens (≥ 4.5:1, WCAG 1.4.3). */
export declare const toneTextClass: Record<OpsTone, string>;
/** Zachte chip/badge-achtergrond + passende tekstkleur. */
export declare const toneSoftClass: Record<OpsTone, string>;
/** Blok-styling (schedule-board assignments, kanban-accenten). */
export declare const toneBlockClass: Record<OpsTone, string>;
/** Linker accentrand (card-feed e.d.). */
export declare const toneBorderLClass: Record<OpsTone, string>;
//# sourceMappingURL=tones.d.ts.map