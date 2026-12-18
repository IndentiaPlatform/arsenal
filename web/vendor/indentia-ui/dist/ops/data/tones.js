/**
 * Gedeelde tone-mapping voor de ops/data-componenten (C014–C056).
 * Mapt semantische tonen op theme-tokens (chart-1..5 / destructive) — nooit
 * hardcoded kleuren, zodat licht/donker via `.dark`/`[data-iu-theme="dark"]` werkt.
 * Ref screenshots 010/011 (Hertz), 004 (NSCALE), 041 (USG).
 */
/** Massieve dot/indicator (status-bolletjes, accenten). */
export const toneDotClass = {
    teal: "bg-chart-1",
    cyan: "bg-chart-2",
    violet: "bg-chart-3",
    amber: "bg-chart-4",
    slate: "bg-chart-5",
    red: "bg-destructive",
};
/** Tekstkleur per tone — on-tint fg-tokens (≥ 4.5:1, WCAG 1.4.3). */
export const toneTextClass = {
    teal: "text-tone-teal-fg",
    cyan: "text-tone-cyan-fg",
    violet: "text-tone-violet-fg",
    amber: "text-tone-amber-fg",
    slate: "text-tone-slate-fg",
    red: "text-tone-red-fg",
};
/** Zachte chip/badge-achtergrond + passende tekstkleur. */
export const toneSoftClass = {
    teal: "bg-chart-1/15 text-tone-teal-fg",
    cyan: "bg-chart-2/15 text-tone-cyan-fg",
    violet: "bg-chart-3/15 text-tone-violet-fg",
    amber: "bg-chart-4/15 text-tone-amber-fg",
    slate: "bg-chart-5/15 text-tone-slate-fg",
    red: "bg-destructive/15 text-tone-red-fg",
};
/** Blok-styling (schedule-board assignments, kanban-accenten). */
export const toneBlockClass = {
    teal: "bg-chart-1/25 border-chart-1/60",
    cyan: "bg-chart-2/25 border-chart-2/60",
    violet: "bg-chart-3/25 border-chart-3/60",
    amber: "bg-chart-4/25 border-chart-4/60",
    slate: "bg-chart-5/25 border-chart-5/60",
    red: "bg-destructive/25 border-destructive/60",
};
/** Linker accentrand (card-feed e.d.). */
export const toneBorderLClass = {
    teal: "border-l-chart-1",
    cyan: "border-l-chart-2",
    violet: "border-l-chart-3",
    amber: "border-l-chart-4",
    slate: "border-l-chart-5",
    red: "border-l-destructive",
};
//# sourceMappingURL=tones.js.map