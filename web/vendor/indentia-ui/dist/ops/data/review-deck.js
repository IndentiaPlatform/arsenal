"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { useCallback, useEffect, useRef, useState } from "react";
import { ExternalLink, Heart, Sparkles, Wind } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { SwipeCard } from "./swipe-card.js";
import { TagChipRow } from "./tag-chip.js";
const NL_LABELS = {
    keep: "Bewaren",
    discard: "Loslaten",
    hint: "swipe de kaart, of gebruik de pijltjestoetsen",
    summaryHeading: "Samenvatting",
    adviceHeading: "Advies",
    openOriginal: "Open origineel",
    summaryUnavailable: "Te weinig inhoud voor een samenvatting.",
    adviceUnavailable: "Geen advies beschikbaar.",
    suggestedTitle: "Aanbevolen op basis van het AI-advies",
};
const EXIT_MS = 200;
export function ReviewDeck({ cards, onDecide, insight, onTopCardChange, onFinished, keyboard = true, showInsight = true, compact = false, labels: labelOverrides, className, }) {
    const labels = { ...NL_LABELS, ...labelOverrides };
    const [idx, setIdx] = useState(0);
    const [exiting, setExiting] = useState(null);
    const stats = useRef({ kept: 0, discarded: 0 });
    const finished = useRef(false);
    const top = cards[idx];
    const visible = cards.slice(idx, idx + 3);
    useEffect(() => {
        if (top)
            onTopCardChange?.(top);
    }, [top, onTopCardChange]);
    useEffect(() => {
        if (!top && cards.length > 0 && !finished.current) {
            finished.current = true;
            onFinished?.(stats.current);
        }
    }, [top, cards.length, onFinished]);
    const advance = useCallback((card, decision) => {
        if (decision === "keep")
            stats.current.kept += 1;
        else
            stats.current.discarded += 1;
        onDecide(card, decision);
        setExiting(null);
        setIdx((i) => i + 1);
    }, [onDecide]);
    // Swipe: SwipeCard heeft de kaart al laten wegvliegen — direct door.
    const onSwipe = useCallback((decision) => {
        if (top && !exiting)
            advance(top, decision);
    }, [top, exiting, advance]);
    // Knop/toets: zelf de fly-out spelen, daarna door.
    const decide = useCallback((decision) => {
        if (!top || exiting)
            return;
        setExiting(decision);
        window.setTimeout(() => advance(top, decision), EXIT_MS);
    }, [top, exiting, advance]);
    useEffect(() => {
        if (!keyboard || !top)
            return;
        const onKey = (e) => {
            if (e.key === "ArrowLeft") {
                e.preventDefault();
                decide("discard");
            }
            else if (e.key === "ArrowRight") {
                e.preventDefault();
                decide("keep");
            }
        };
        window.addEventListener("keydown", onKey);
        return () => window.removeEventListener("keydown", onKey);
    }, [keyboard, top, decide]);
    if (cards.length === 0 || !top)
        return null;
    const progress = (idx / cards.length) * 100;
    const suggested = exiting ? null : (insight?.advice?.action ?? null);
    return (_jsxs("div", { className: cn("flex w-full flex-col", className), children: [_jsxs("div", { className: cn("flex items-center gap-3", compact ? "mb-4" : "mb-8"), children: [_jsx("div", { className: "h-[3px] flex-1 overflow-hidden rounded-full bg-border", children: _jsx("div", { className: "h-full rounded-full bg-primary transition-all duration-500", style: { width: `${progress}%` } }) }), _jsxs("span", { className: "shrink-0 font-mono text-[11px] text-muted-foreground", children: [Math.min(idx + 1, cards.length), " / ", cards.length] })] }), _jsx("div", { className: "relative", style: { minHeight: compact ? 140 : 200 }, children: visible.map((card, pos) => pos === 0 ? (_jsx(SwipeCard, { onSwipeRight: () => onSwipe("keep"), onSwipeLeft: () => onSwipe("discard"), rightHint: labels.keep, leftHint: labels.discard, className: cn("relative z-30 transition-all duration-200 ease-out", exiting === "keep" && "translate-x-[130%] rotate-6 opacity-0", exiting === "discard" && "-translate-x-[130%] -rotate-6 opacity-0"), children: _jsx(DeckFace, { card: card, compact: compact, openLabel: labels.openOriginal }) }, card.id)) : (_jsx("div", { "aria-hidden": true, className: "absolute inset-x-0 top-0 h-full overflow-hidden transition-all duration-300 ease-out", style: {
                        transform: `translateY(${pos * 12}px) scale(${1 - pos * 0.045})`,
                        opacity: pos === 1 ? 0.6 : 0.3,
                        zIndex: 30 - pos * 10,
                    }, children: _jsx(DeckFace, { card: card, compact: compact, openLabel: labels.openOriginal }) }, card.id))) }), showInsight && (_jsx(InsightPanel, { insight: insight ?? null, compact: compact, labels: labels }, top.id)), _jsxs("div", { className: cn("flex items-center justify-center gap-3", compact ? "mt-5" : "mt-8"), children: [_jsx(ActionButton, { label: labels.discard, kbd: "\u2190", compact: compact, onClick: () => decide("discard"), suggested: suggested === "discard", suggestedTitle: labels.suggestedTitle, tone: "discard", icon: _jsx(Wind, { className: compact ? "size-4" : "size-[17px]" }) }), _jsx(ActionButton, { label: labels.keep, kbd: "\u2192", compact: compact, onClick: () => decide("keep"), suggested: suggested === "keep", suggestedTitle: labels.suggestedTitle, tone: "keep", icon: _jsx(Heart, { className: compact ? "size-4" : "size-[17px]" }) })] }), !compact && (_jsx("p", { className: "mt-4 text-center font-mono text-[10.5px] tracking-[.06em] text-muted-foreground/60", children: labels.hint }))] }));
}
function deriveMonogram(card) {
    const base = card.monogram ?? card.kicker ?? card.title ?? "?";
    return base.replace(/^www\./, "").slice(0, 1).toUpperCase();
}
function DeckFace({ card, compact, openLabel, }) {
    return (_jsxs("div", { className: cn("rounded-3xl border border-border bg-card text-card-foreground shadow-lg", compact ? "p-4" : "p-7"), children: [_jsxs("div", { className: "flex items-start gap-4", children: [_jsx("div", { className: cn("flex shrink-0 items-center justify-center rounded-[14px] font-bold", compact ? "size-9 text-sm" : "size-[52px] text-xl", !card.accent && "bg-primary/10 text-primary"), style: card.accent
                            ? { background: card.accent.bg, color: card.accent.fg }
                            : undefined, children: deriveMonogram(card) }), _jsxs("div", { className: "min-w-0 flex-1", children: [card.kicker && (_jsx("div", { className: "font-mono text-[11px] text-muted-foreground", children: card.kicker })), _jsx("h2", { className: cn("mt-1 line-clamp-3 font-bold tracking-tight break-words", compact ? "text-sm leading-snug" : "text-xl leading-[1.35]"), children: card.title })] })] }), card.blurb && (_jsx("p", { className: cn("text-muted-foreground", compact
                    ? "mt-2 line-clamp-2 text-xs leading-relaxed"
                    : "mt-5 line-clamp-4 text-[13.5px] leading-[1.65]"), children: card.blurb })), card.note && (_jsx("p", { className: cn("line-clamp-2 border-l-2 border-primary/40 pl-3 text-xs leading-relaxed text-muted-foreground italic", compact ? "mt-2" : "mt-4"), children: card.note })), card.tags && card.tags.length > 0 && (_jsx(TagChipRow, { tags: card.tags, max: compact ? 3 : 5, className: compact ? "mt-2" : "mt-5" })), _jsxs("div", { className: cn("flex items-center justify-between border-t border-border/60", compact ? "mt-3 pt-2" : "mt-6 pt-4"), children: [_jsx("span", { className: "font-mono text-[11px] text-muted-foreground", children: card.savedLabel ?? "" }), card.url && (_jsxs("a", { href: card.url, target: "_blank", rel: "noreferrer", onClick: (e) => e.stopPropagation(), onPointerDown: (e) => e.stopPropagation(), className: "inline-flex items-center gap-1 text-[11.5px] font-semibold text-primary transition-opacity hover:opacity-75", children: [openLabel, _jsx(ExternalLink, { className: "size-3" })] }))] })] }));
}
function InsightPanel({ insight, compact, labels, }) {
    const summaryStatus = insight?.summaryStatus ?? (insight?.summary ? "ready" : "loading");
    const adviceStatus = insight?.adviceStatus ?? (insight?.advice ? "ready" : "loading");
    return (_jsxs("div", { className: cn("grid gap-4 rounded-2xl border border-border bg-card/70 backdrop-blur-sm", compact ? "mt-3 p-3" : "mt-5 p-5 sm:grid-cols-[1fr_220px]"), children: [_jsxs("div", { className: "min-w-0", children: [_jsx("p", { className: "font-mono text-[10px] tracking-[.1em] text-muted-foreground uppercase", children: labels.summaryHeading }), summaryStatus === "ready" && insight?.summary ? (_jsx("p", { className: cn("mt-2 leading-relaxed text-muted-foreground", compact ? "line-clamp-3 text-xs" : "line-clamp-5 text-[12.5px]"), children: insight.summary })) : summaryStatus === "unavailable" ? (_jsx("p", { className: "mt-2 text-xs text-muted-foreground/70 italic", children: labels.summaryUnavailable })) : (_jsxs("div", { className: "mt-2.5 space-y-2", "aria-label": `${labels.summaryHeading}…`, children: [_jsx("div", { className: "h-[11px] w-full animate-pulse rounded bg-border" }), _jsx("div", { className: "h-[11px] w-[88%] animate-pulse rounded bg-border" })] }))] }), _jsxs("div", { className: cn("min-w-0", !compact && "sm:border-l sm:border-border/60 sm:pl-5"), children: [_jsxs("p", { className: "flex items-center gap-1 font-mono text-[10px] tracking-[.1em] text-muted-foreground uppercase", children: [_jsx(Sparkles, { className: "size-3" }), labels.adviceHeading] }), adviceStatus === "ready" && insight?.advice ? (_jsxs("div", { className: "mt-2", children: [_jsxs("span", { className: cn("inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[11.5px] font-semibold", insight.advice.action === "keep"
                                    ? "bg-primary/10 text-primary"
                                    : "bg-destructive/10 text-destructive"), children: [insight.advice.action === "keep" ? (_jsx(Heart, { className: "size-3" })) : (_jsx(Wind, { className: "size-3" })), insight.advice.action === "keep" ? labels.keep : labels.discard] }), _jsx("p", { className: "mt-2 text-xs leading-relaxed text-muted-foreground", children: insight.advice.reason })] })) : adviceStatus === "unavailable" ? (_jsx("p", { className: "mt-2 text-xs text-muted-foreground/70 italic", children: labels.adviceUnavailable })) : (_jsxs("div", { className: "mt-2.5 space-y-2", "aria-label": `${labels.adviceHeading}…`, children: [_jsx("div", { className: "h-[22px] w-[92px] animate-pulse rounded-full bg-border" }), _jsx("div", { className: "h-[11px] w-full animate-pulse rounded bg-border/60" })] }))] })] }));
}
function ActionButton({ label, kbd, onClick, icon, tone, suggested, suggestedTitle, compact, }) {
    return (_jsxs("button", { type: "button", onClick: onClick, title: suggested ? suggestedTitle : undefined, className: cn("relative flex items-center justify-center gap-2 rounded-full font-semibold transition-all hover:-translate-y-px", compact
            ? "min-w-[110px] px-4 py-2 text-xs"
            : "min-w-[150px] px-6 py-3 text-sm", tone === "keep"
            ? "bg-primary text-primary-foreground shadow-lg hover:opacity-90"
            : "border border-border bg-card text-muted-foreground hover:border-destructive/40 hover:bg-destructive/5 hover:text-destructive", suggested &&
            (tone === "keep"
                ? "ring-2 ring-primary/50 ring-offset-2 ring-offset-background"
                : "ring-2 ring-destructive/50 ring-offset-2 ring-offset-background")), children: [suggested && (_jsx("span", { "aria-label": suggestedTitle, className: cn("absolute -top-2 -right-1 flex size-5 items-center justify-center rounded-full text-white shadow-md", tone === "keep" ? "bg-primary" : "bg-destructive"), children: _jsx(Sparkles, { className: "size-3" }) })), icon, label, _jsx("span", { className: "ml-1 rounded-[5px] border border-current/20 px-1.5 py-px font-mono text-[10px] opacity-60", children: kbd })] }));
}
//# sourceMappingURL=review-deck.js.map