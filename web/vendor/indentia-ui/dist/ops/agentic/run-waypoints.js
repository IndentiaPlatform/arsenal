"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import * as React from "react";
import { ChevronDown, Play, Square } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { fillStep, resolveRunWaypointsLabels } from "./run-waypoints-labels.js";
// ─── tones ──────────────────────────────────────────────────────────────────
const ATTENTION = {
    amber: {
        text: "text-tone-amber-fg",
        stroke: "stroke-chart-4",
        fill: "fill-chart-4",
        bar: "bg-chart-4",
        track: "bg-chart-4/25",
        card: "border-chart-4/30 bg-chart-4/10",
        other: "border-chart-4/40",
        shimmer: "via-chart-4/60",
    },
    violet: {
        text: "text-tone-violet-fg",
        stroke: "stroke-chart-3",
        fill: "fill-chart-3",
        bar: "bg-chart-3",
        track: "bg-chart-3/25",
        card: "border-chart-3/30 bg-chart-3/10",
        other: "border-chart-3/40",
        shimmer: "via-chart-3/60",
    },
};
/** Steps open by default: the ones that still have something to say. */
const OPEN_BY_DEFAULT = new Set(["active", "waiting", "stopped", "failed"]);
const REACHED = new Set(["active", "waiting", "done", "stopped", "failed"]);
const EASE_HEIGHT = "ease-[cubic-bezier(0.45,0,0.4,1)]";
// ─── small hooks ────────────────────────────────────────────────────────────
const REDUCE = "(prefers-reduced-motion: reduce)";
function subscribeReduced(cb) {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function")
        return () => undefined;
    const m = window.matchMedia(REDUCE);
    m.addEventListener?.("change", cb);
    return () => m.removeEventListener?.("change", cb);
}
const getReduced = () => typeof window !== "undefined" && typeof window.matchMedia === "function" && window.matchMedia(REDUCE).matches;
function useReducedMotion() {
    return React.useSyncExternalStore(subscribeReduced, getReduced, () => false);
}
/** True from the first frame after mount: things that appear later animate in, the first render does not. */
const SettledContext = React.createContext(false);
/** Keeps the last value for `ms` after it goes away, so it can animate out. */
function usePresence(value, ms) {
    const [kept, setKept] = React.useState(value);
    const [leaving, setLeaving] = React.useState(false);
    if (value !== undefined && (kept !== value || leaving)) {
        setKept(value);
        setLeaving(false);
    }
    else if (value === undefined && kept !== undefined && !leaving) {
        setLeaving(true);
    }
    React.useEffect(() => {
        if (!leaving)
            return;
        const t = setTimeout(() => {
            setKept(undefined);
            setLeaving(false);
        }, ms);
        return () => clearTimeout(t);
    }, [leaving, ms]);
    return { item: value ?? kept, leaving };
}
/** A unique id that is valid in a CSS selector. */
function useDomId(prefix) {
    return `${prefix}-${React.useId().replace(/[^a-zA-Z0-9_-]/g, "")}`;
}
// ─── icons ──────────────────────────────────────────────────────────────────
function StepIcon({ status, policy, attention }) {
    const common = { width: 18, height: 18, viewBox: "0 0 18 18", fill: "none", "aria-hidden": true };
    switch (status) {
        case "done":
            return (_jsxs("svg", { ...common, className: "text-primary", children: [_jsx("circle", { cx: "9", cy: "9", r: "7.25", stroke: "currentColor", strokeWidth: "1.5" }), _jsx("path", { d: "M5.75 9.25 8 11.5l4.25-4.75", stroke: "currentColor", strokeWidth: "1.6", strokeLinecap: "round", strokeLinejoin: "round" })] }));
        case "active":
            return (_jsxs("svg", { ...common, className: "text-primary", children: [_jsx("circle", { cx: "9", cy: "9", r: "7.25", stroke: "currentColor", strokeWidth: "1.5" }), _jsx("circle", { cx: "9", cy: "9", r: "3", fill: "currentColor" })] }));
        case "waiting":
            return (_jsxs("svg", { ...common, className: attention.text, children: [_jsx("circle", { cx: "9", cy: "9", r: "7.25", stroke: "currentColor", strokeWidth: "1.5", strokeDasharray: "2.6 2.4" }), _jsx("path", { d: "M9 5.9 12.1 9 9 12.1 5.9 9Z", fill: "currentColor" })] }));
        case "stopped":
            return (_jsxs("svg", { ...common, className: "text-muted-foreground", children: [_jsx("circle", { cx: "9", cy: "9", r: "7.25", stroke: "currentColor", strokeWidth: "1.5", strokeDasharray: "2.6 2.4" }), _jsx("rect", { x: "6.5", y: "6.5", width: "5", height: "5", rx: "1", fill: "currentColor" })] }));
        case "failed":
            return (_jsxs("svg", { ...common, className: "text-destructive", children: [_jsx("circle", { cx: "9", cy: "9", r: "7.25", stroke: "currentColor", strokeWidth: "1.5" }), _jsx("path", { d: "m6.5 6.5 5 5m0-5-5 5", stroke: "currentColor", strokeWidth: "1.6", strokeLinecap: "round" })] }));
        case "skipped":
            return (_jsxs("svg", { ...common, className: "text-muted-foreground/70", children: [_jsx("circle", { cx: "9", cy: "9", r: "7.25", stroke: "currentColor", strokeWidth: "1.5", strokeDasharray: "1.2 2.6" }), _jsx("path", { d: "M6.25 9h5.5", stroke: "currentColor", strokeWidth: "1.5", strokeLinecap: "round" })] }));
        default:
            if (policy === "asks-first" || policy === "never") {
                return (_jsxs("svg", { ...common, className: policy === "never" ? "text-muted-foreground" : attention.text, children: [_jsx("circle", { cx: "9", cy: "9", r: "7.25", stroke: "currentColor", strokeWidth: "1.5", strokeDasharray: "2.6 2.4" }), _jsx("circle", { cx: "9", cy: "9", r: "2", fill: "currentColor" })] }));
            }
            return (_jsx("svg", { ...common, className: "text-muted-foreground/60", children: _jsx("circle", { cx: "9", cy: "9", r: "7.25", stroke: "currentColor", strokeWidth: "1.5" }) }));
    }
}
const X_ICON = 12;
const X_MARK = 40;
const ICON_GAP = 11;
const DOT_GAP = 5;
const sCurve = (x1, y1, x2, y2) => {
    const my = (y1 + y2) / 2;
    return `M${x1} ${y1}C${x1} ${my} ${x2} ${my} ${x2} ${y2}`;
};
function computeGeometry(list) {
    const base = list.getBoundingClientRect();
    const steps = Array.from(list.children).filter((c) => c instanceof HTMLElement && c.dataset.wpStep != null);
    const info = steps.map((li) => {
        const icon = li.querySelector("[data-wp-icon]")?.getBoundingClientRect();
        const cy = icon ? icon.top + icon.height / 2 - base.top : 0;
        const clip = li.querySelector("[data-wp-clip]")?.getBoundingClientRect();
        const marks = clip && clip.height > 1
            ? Array.from(li.querySelectorAll("[data-wp-mark]"))
                .map((m) => {
                const r = m.getBoundingClientRect();
                return { id: m.dataset.wpMark ?? "", y: r.top - base.top + r.height / 2, kind: (m.dataset.kind ?? "sub"), tone: (m.dataset.tone ?? "pending") };
            })
                .filter((m) => m.y <= clip.bottom - base.top - 4 && m.y >= clip.top - base.top)
            : [];
        return { id: li.dataset.wpStep ?? "", cy, marks, reached: li.dataset.reached === "true" };
    });
    const segs = [];
    const dots = [];
    info.forEach((s, i) => {
        const next = info[i + 1];
        const nextTone = next?.reached ? "reached" : "pending";
        const gap = (k) => (k === "notice" ? 0 : DOT_GAP);
        if (s.marks.length) {
            const first = s.marks[0];
            segs.push({ id: `${s.id}:out`, d: sCurve(X_ICON, s.cy + ICON_GAP, X_MARK, first.y - gap(first.kind)), tone: first.tone });
            s.marks.forEach((m, j) => {
                dots.push({ id: m.id, y: m.y, kind: m.kind, tone: m.tone });
                const after = s.marks[j + 1];
                if (after)
                    segs.push({ id: after.id, d: `M${X_MARK} ${m.y + gap(m.kind)}L${X_MARK} ${after.y - gap(after.kind)}`, tone: after.tone });
            });
            if (next) {
                const last = s.marks[s.marks.length - 1];
                const y1 = last.y + gap(last.kind);
                const y2 = next.cy - ICON_GAP;
                const bend = Math.max(y1, y2 - 28);
                const d = y2 - y1 < 28
                    ? sCurve(X_MARK, y1, X_ICON, y2)
                    : `M${X_MARK} ${y1}L${X_MARK} ${bend}C${X_MARK} ${bend + 12} ${X_ICON} ${bend + 12} ${X_ICON} ${bend + 24}L${X_ICON} ${y2}`;
                segs.push({ id: `${s.id}:back`, d, tone: last.kind === "notice" ? "muted" : nextTone });
            }
        }
        else if (next) {
            segs.push({ id: `${s.id}:line`, d: `M${X_ICON} ${s.cy + ICON_GAP}L${X_ICON} ${next.cy - ICON_GAP}`, tone: nextTone });
        }
    });
    return { segs, dots };
}
/** A reached segment, drawn along its length when it appears after the first render (stroke-dashoffset). */
function DrawnPath({ d, animate }) {
    const [draw] = React.useState(animate);
    return _jsx("path", { d: d, pathLength: 1, strokeDasharray: "1 1", className: cn("stroke-primary", draw && "animate-iu-wp-draw motion-reduce:animate-none") });
}
function QuestionDot({ y, animate, attention }) {
    const [pop] = React.useState(animate);
    return (_jsxs("g", { className: pop ? "animate-iu-wp-pop motion-reduce:animate-none" : undefined, style: { transformOrigin: `${X_MARK}px ${y}px` }, children: [_jsx("circle", { cx: X_MARK, cy: y, r: 6.5, className: cn(attention.fill, "opacity-25") }), _jsx("circle", { cx: X_MARK, cy: y, r: 3.5, className: attention.fill })] }));
}
function Connector({ listRef, signature, attention }) {
    const settled = React.useContext(SettledContext);
    const [geo, setGeo] = React.useState({ segs: [], dots: [] });
    React.useLayoutEffect(() => {
        const list = listRef.current;
        if (!list)
            return;
        let raf = 0;
        const measure = () => {
            raf = 0;
            setGeo(computeGeometry(list));
        };
        measure();
        if (typeof ResizeObserver === "undefined")
            return;
        const schedule = () => {
            if (!raf)
                raf = requestAnimationFrame(measure);
        };
        const ro = new ResizeObserver(schedule);
        ro.observe(list);
        list.querySelectorAll("[data-wp-clip]").forEach((el) => ro.observe(el));
        return () => {
            ro.disconnect();
            if (raf)
                cancelAnimationFrame(raf);
        };
    }, [listRef, signature]);
    return (_jsxs("svg", { "aria-hidden": true, className: "pointer-events-none absolute inset-y-0 left-0 h-full w-12 overflow-visible", "data-slot": "run-waypoints-connector", children: [_jsxs("g", { fill: "none", strokeWidth: "1.5", strokeLinecap: "round", children: [geo.segs.map((s) => (_jsx("path", { d: s.d, className: "stroke-border" }, `b:${s.id}`))), geo.segs
                        .filter((s) => s.tone === "reached")
                        .map((s) => (_jsx(DrawnPath, { d: s.d, animate: settled }, `r:${s.id}`)))] }), geo.dots.map((d) => d.kind === "notice" ? null : d.kind === "question" ? (_jsx(QuestionDot, { y: d.y, animate: settled, attention: attention }, d.id)) : d.kind === "error" ? (_jsx("circle", { cx: X_MARK, cy: d.y, r: 3, className: "fill-destructive" }, d.id)) : (_jsx("circle", { cx: X_MARK, cy: d.y, r: 3, strokeWidth: 1.5, className: cn("fill-card", d.tone === "reached" && d.kind === "sub" ? "stroke-primary" : "stroke-muted-foreground/50") }, d.id)))] }));
}
// ─── parts ──────────────────────────────────────────────────────────────────
/** Re-mounts on a new value so the swap animates (blurred cross-fade, ~180 ms in the reference). */
function Swap({ value, className, children }) {
    const [prev, setPrev] = React.useState(value);
    const [changes, setChanges] = React.useState(0);
    if (prev !== value) {
        setPrev(value);
        setChanges(changes + 1);
    }
    return (_jsx("span", { className: cn("inline-block", changes > 0 && "animate-iu-wp-in motion-reduce:animate-none", className), children: children }, changes));
}
/** Grid-rows height animation: 480 ms ease-in-out open, as measured; content is inert while closed. */
function Collapse({ open, id, children, className }) {
    return (_jsx("div", { id: id, className: cn("grid transition-[grid-template-rows,opacity] motion-reduce:transition-none", EASE_HEIGHT, open ? "grid-rows-[1fr] opacity-100 duration-[480ms]" : "grid-rows-[0fr] opacity-0 duration-[360ms]", className), inert: !open, "aria-hidden": open ? undefined : true, children: _jsx("div", { "data-wp-clip": true, className: "min-h-0 overflow-hidden", children: children }) }));
}
/** A row that grows in when it appears after the first render. */
function Enter({ children, className }) {
    const settled = React.useContext(SettledContext);
    const [enter] = React.useState(settled);
    return (_jsx("div", { className: cn("grid grid-rows-[1fr]", enter && "animate-iu-wp-row-in motion-reduce:animate-none", className), children: _jsx("div", { className: "min-h-0", children: children }) }));
}
/** Rendered while a part animates out: collapses height and fades. */
function Leave({ leaving, children }) {
    return (_jsx("div", { className: cn("grid transition-[grid-template-rows,opacity] duration-200 ease-out motion-reduce:transition-none", leaving ? "grid-rows-[0fr] opacity-0" : "grid-rows-[1fr] opacity-100"), children: _jsx("div", { className: "min-h-0 overflow-hidden", children: children }) }));
}
const CHAR_MS = 32;
const MAX_TYPE_MS = 1200;
function SubItemRow({ item, tone, attention, labels }) {
    const settled = React.useContext(SettledContext);
    const reduced = useReducedMotion();
    const [shown, setShown] = React.useState(settled && !reduced ? 0 : item.label.length);
    const len = item.label.length;
    React.useEffect(() => {
        if (shown >= len)
            return;
        if (reduced) {
            setShown(len);
            return;
        }
        const per = Math.max(1, Math.ceil((len * CHAR_MS) / MAX_TYPE_MS));
        const t = setTimeout(() => setShown((s) => Math.min(len, s + per)), CHAR_MS);
        return () => clearTimeout(t);
    }, [shown, len, reduced]);
    const typing = shown < len;
    const diff = item.added != null || item.removed != null;
    return (_jsx(Enter, { children: _jsxs("div", { className: "relative flex min-h-5 items-start gap-3 py-0.5 pl-2 text-[13px] leading-5", "data-slot": "run-waypoints-subitem", children: [_jsx("span", { "data-wp-mark": item.id, "data-kind": "sub", "data-tone": tone, "aria-hidden": true, className: "absolute top-0.5 left-0 h-5 w-0" }), _jsxs("span", { className: "min-w-0 flex-1 text-foreground/90", children: [_jsx("span", { className: "sr-only", children: item.label }), _jsx("span", { "aria-hidden": true, children: item.label.slice(0, shown) }), typing || item.live ? (_jsx("span", { "aria-hidden": true, className: "ml-px inline-block h-[1.05em] w-px translate-y-[0.15em] bg-primary animate-iu-wp-caret motion-reduce:animate-none" })) : null] }), item.detail ? (_jsx("span", { className: cn("shrink-0 font-mono text-[11px] leading-5 transition-opacity duration-200", item.detailTone === "attention" ? attention.text : "text-muted-foreground", typing ? "opacity-0" : "opacity-100"), children: item.detail })) : null, diff ? (_jsxs("span", { className: cn("shrink-0 font-mono text-[11px] leading-5 text-muted-foreground tabular-nums transition-opacity duration-200", typing ? "opacity-0" : "opacity-100"), children: [item.added != null ? (_jsxs("span", { children: [_jsxs("span", { "aria-hidden": true, children: ["+", item.added] }), _jsx("span", { className: "sr-only", children: `${item.added} ${labels.added}` })] })) : null, item.added != null && item.removed != null ? " " : null, item.removed != null ? (_jsxs("span", { children: [_jsxs("span", { "aria-hidden": true, children: ["\u2212", item.removed] }), _jsx("span", { className: "sr-only", children: `${item.removed} ${labels.removed}` })] })) : null] })) : null] }) }));
}
const focusRing = "outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-1 focus-visible:ring-offset-card";
function QuestionCard({ stepId, question, attention, labels, onAnswer, stopped, }) {
    const promptId = useDomId("wp-q");
    const [chosen, setChosen] = React.useState(null);
    const [other, setOther] = React.useState(null);
    const selected = question.answer ?? chosen;
    const locked = question.disabled || !onAnswer || selected != null;
    const choose = (optionId) => {
        if (locked)
            return;
        setChosen(optionId);
        onAnswer?.(stepId, { optionId });
    };
    const send = () => {
        const text = (other ?? "").trim();
        if (!text || locked)
            return;
        setChosen("__other");
        setOther(null);
        onAnswer?.(stepId, { text });
    };
    const onKeyDown = (e) => {
        if (e.key !== "ArrowRight" && e.key !== "ArrowLeft")
            return;
        const buttons = Array.from(e.currentTarget.querySelectorAll("button:not([disabled])"));
        const i = buttons.indexOf(document.activeElement);
        if (i < 0)
            return;
        e.preventDefault();
        buttons[(i + (e.key === "ArrowRight" ? 1 : buttons.length - 1)) % buttons.length]?.focus();
    };
    return (_jsxs("div", { className: cn("relative rounded-lg border px-2 pt-2.5 pb-3", attention.card, stopped && "opacity-70"), "data-slot": "run-waypoints-question", children: [_jsx("span", { "data-wp-mark": `${stepId}:question`, "data-kind": "question", "data-tone": "reached", "aria-hidden": true, className: "absolute top-2.5 left-0 h-5 w-0" }), _jsx("p", { id: promptId, className: "text-[13px] leading-5 text-foreground", children: question.prompt }), _jsxs("div", { role: "group", "aria-labelledby": promptId, className: "mt-2.5 flex flex-wrap gap-1.5", onKeyDown: onKeyDown, children: [question.options.map((o) => {
                        const on = selected === o.id;
                        return (_jsx("button", { type: "button", "aria-pressed": on, disabled: locked && !on, onClick: () => choose(o.id), className: cn("h-7 rounded-md border px-2.5 text-[13px] transition-colors duration-150 motion-reduce:transition-none", focusRing, on
                                ? "border-foreground bg-foreground text-background"
                                : "border-border bg-background text-foreground hover:bg-muted disabled:cursor-not-allowed disabled:opacity-50"), children: o.label }, o.id));
                    }), question.allowOther && other == null ? (_jsx("button", { type: "button", disabled: locked, "aria-pressed": selected === "__other", onClick: () => setOther(""), className: cn("h-7 rounded-md border bg-transparent px-2.5 text-[13px] text-muted-foreground transition-colors hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50", attention.other, focusRing), children: labels.other })) : null] }), other != null ? (_jsxs("form", { className: "mt-2 flex items-center gap-1.5", onSubmit: (e) => {
                    e.preventDefault();
                    send();
                }, children: [_jsx("input", { 
                        // The person just asked for this field.
                        autoFocus: true, value: other, onChange: (e) => setOther(e.target.value), onKeyDown: (e) => {
                            if (e.key === "Escape") {
                                e.preventDefault();
                                setOther(null);
                            }
                        }, "aria-label": labels.otherPlaceholder, placeholder: labels.otherPlaceholder, className: cn("h-7 min-w-0 flex-1 rounded-md border border-border bg-background px-2 text-[13px] text-foreground placeholder:text-muted-foreground", focusRing) }), _jsx("button", { type: "submit", disabled: !other.trim(), className: cn("h-7 rounded-md bg-foreground px-2.5 text-[13px] text-background disabled:opacity-50", focusRing), children: labels.send }), _jsx("button", { type: "button", onClick: () => setOther(null), className: cn("h-7 rounded-md px-2 text-[13px] text-muted-foreground hover:text-foreground", focusRing), children: labels.cancel })] })) : null, question.hint ? _jsx("p", { className: "mt-2 text-xs text-muted-foreground", children: question.hint }) : null] }));
}
function StoppedNotice({ stepId, labels, onResume, onStartOver, }) {
    return (_jsxs("div", { className: "relative rounded-lg bg-muted/70 px-2 pt-2.5 pb-3", "data-slot": "run-waypoints-stopped", children: [_jsx("span", { "data-wp-mark": `${stepId}:notice`, "data-kind": "notice", "data-tone": "muted", "aria-hidden": true, className: "absolute top-2.5 left-0 h-5 w-0" }), _jsxs("p", { className: "flex gap-2 text-[13px] leading-5 text-muted-foreground", children: [_jsx(Square, { "aria-hidden": true, className: "mt-[5px] size-2.5 shrink-0 fill-current" }), _jsx("span", { children: labels.stoppedNotice })] }), onResume || onStartOver ? (_jsxs("div", { className: "mt-2.5 flex flex-wrap gap-1.5", children: [onResume ? (_jsx("button", { type: "button", onClick: onResume, className: cn("h-7 rounded-md bg-foreground px-2.5 text-[13px] font-medium text-background hover:bg-foreground/90", focusRing), children: labels.resume })) : null, onStartOver ? (_jsx("button", { type: "button", onClick: onStartOver, className: cn("h-7 rounded-md border border-border bg-background px-2.5 text-[13px] text-foreground hover:bg-muted", focusRing), children: labels.startOver })) : null] })) : null] }));
}
function stepWord(step, labels) {
    switch (step.status) {
        case "waiting":
            return { text: labels.needsYou, tone: "attention" };
        case "active":
            return { text: step.activity || labels.running, tone: "primary" };
        case "stopped":
            return { text: labels.stopped, tone: "muted" };
        case "failed":
            return { text: labels.failed, tone: "destructive" };
        case "skipped":
            return { text: labels.skipped, tone: "muted" };
        case "pending":
            if (step.policy === "asks-first")
                return { text: labels.asksFirst, tone: "attention" };
            if (step.policy === "never")
                return { text: labels.humanOnly, tone: "muted" };
            return null;
        default:
            return null;
    }
}
function StepItem({ step, current, open, showNotice, attention, labels, onToggle, onAnswer, onResume, onStartOver, }) {
    const bodyId = useDomId("wp-body");
    const [prevStatus, setPrevStatus] = React.useState(step.status);
    const [sheen, setSheen] = React.useState(0);
    const [pops, setPops] = React.useState(0);
    if (prevStatus !== step.status) {
        setPrevStatus(step.status);
        setPops(pops + 1);
        if (step.status === "done")
            setSheen(sheen + 1);
    }
    const question = usePresence(step.question, 220);
    const notice = usePresence(showNotice ? true : undefined, 220);
    const subs = step.subItems ?? [];
    const reached = REACHED.has(step.status);
    const hasBody = subs.length > 0 || !!question.item || !!notice.item || !!step.note || !!step.error;
    const word = stepWord(step, labels);
    const pending = step.status === "pending" || step.status === "skipped";
    const subTone = reached ? "reached" : "pending";
    const head = (_jsxs(_Fragment, { children: [_jsx("span", { "data-wp-icon": true, className: "relative z-[1] flex size-6 shrink-0 items-center justify-center", children: _jsx("span", { className: cn("flex", pops > 0 && "animate-iu-wp-pop motion-reduce:animate-none"), children: _jsx(StepIcon, { status: step.status, policy: step.policy, attention: attention }) }, pops) }), _jsx("span", { className: cn("min-w-0 flex-1 truncate text-left text-sm leading-6", pending ? "text-muted-foreground" : "text-foreground", current && "font-medium"), children: step.label }), word ? (_jsx(Swap, { value: word.text, className: cn("shrink-0 text-[13px] leading-6", word.tone === "attention" && attention.text, word.tone === "primary" && "text-primary", word.tone === "muted" && "text-muted-foreground", word.tone === "destructive" && "text-destructive"), children: word.text })) : null, _jsx("span", { className: "min-w-10 shrink-0 text-right text-[13px] leading-6 whitespace-nowrap text-muted-foreground tabular-nums", children: step.duration ?? "" }), hasBody ? (_jsx(ChevronDown, { "aria-hidden": true, className: cn("size-3.5 shrink-0 text-muted-foreground transition-[transform,opacity] duration-300 motion-reduce:transition-none", open ? "rotate-180" : "rotate-0", "opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100 [@media(hover:none)]:opacity-100") })) : (_jsx("span", { "aria-hidden": true, className: "w-3.5 shrink-0" })), sheen ? (_jsx("span", { "aria-hidden": true, className: "pointer-events-none absolute inset-0 overflow-hidden rounded-md motion-reduce:hidden", children: _jsx("span", { className: "absolute inset-0 bg-linear-to-r from-transparent via-primary/15 to-transparent animate-iu-wp-sheen" }, sheen) })) : null] }));
    const rowClass = "group relative -mx-2 flex min-h-9 w-[calc(100%+16px)] items-center gap-3 rounded-md px-2";
    return (_jsxs("li", { "data-wp-step": step.id, "data-reached": reached ? "true" : "false", "data-status": step.status, "aria-current": current ? "step" : undefined, className: "relative", children: [hasBody ? (_jsxs("button", { type: "button", "aria-expanded": open, "aria-controls": bodyId, onClick: () => onToggle(!open), className: cn(rowClass, "cursor-pointer transition-colors duration-150 hover:bg-muted/60 motion-reduce:transition-none", focusRing), children: [head, _jsx("span", { className: "sr-only", children: open ? labels.collapse : labels.expand })] })) : (_jsx("div", { className: rowClass, children: head })), hasBody ? (_jsx(Collapse, { open: open, id: bodyId, children: _jsxs("div", { className: "flex flex-col gap-1 pt-0.5 pb-2 pl-[46px]", children: [subs.length ? (_jsx("div", { className: "flex flex-col", role: "list", children: subs.map((it) => (_jsx("div", { role: "listitem", children: _jsx(SubItemRow, { item: it, tone: subTone, attention: attention, labels: labels }) }, it.id))) })) : null, step.note ? (_jsxs("div", { className: "relative pl-2 text-[13px] leading-5 text-muted-foreground italic", children: [_jsx("span", { "data-wp-mark": `${step.id}:note`, "data-kind": "note", "data-tone": "muted", "aria-hidden": true, className: "absolute top-0 left-0 h-5 w-0" }), step.note] })) : null, step.error ? (_jsxs("div", { className: "relative pl-2 text-[13px] leading-5 text-destructive", children: [_jsx("span", { "data-wp-mark": `${step.id}:error`, "data-kind": "error", "data-tone": "muted", "aria-hidden": true, className: "absolute top-0 left-0 h-5 w-0" }), step.error] })) : null, question.item ? (_jsx(Leave, { leaving: question.leaving, children: _jsx(Enter, { className: "pt-1", children: _jsx(QuestionCard, { stepId: step.id, question: question.item, attention: attention, labels: labels, onAnswer: onAnswer, stopped: showNotice }) }) })) : null, notice.item ? (_jsx(Leave, { leaving: notice.leaving, children: _jsx(Enter, { className: "pt-1", children: _jsx(StoppedNotice, { stepId: step.id, labels: labels, onResume: onResume, onStartOver: onStartOver }) }) })) : null] }) })) : null] }));
}
function Segment({ step, attention }) {
    const p = Math.max(0, Math.min(1, step.progress ?? 0));
    const fill = step.status === "done"
        ? { cls: "bg-primary", f: 1 }
        : step.status === "active"
            ? { cls: "bg-primary", f: p }
            : step.status === "waiting"
                ? { cls: attention.bar, f: p }
                : step.status === "stopped"
                    ? { cls: "bg-muted-foreground/60", f: p }
                    : step.status === "failed"
                        ? { cls: "bg-destructive", f: 1 }
                        : step.status === "skipped"
                            ? { cls: "bg-muted-foreground/30", f: 1 }
                            : { cls: "", f: 0 };
    const track = step.status === "active" ? "bg-primary/20" : step.status === "waiting" ? attention.track : step.status === "stopped" ? "bg-muted-foreground/25" : "bg-border";
    return (_jsxs("span", { className: cn("relative h-[3px] flex-1 overflow-hidden rounded-full transition-colors duration-300", track), "data-status": step.status, children: [_jsx("span", { className: cn("absolute inset-0 origin-left rounded-full transition-transform duration-[360ms] ease-[cubic-bezier(0.4,0,0.2,1)] motion-reduce:transition-none", fill.cls), style: { transform: `scaleX(${fill.f})` } }), step.status === "waiting" ? (_jsx("span", { "aria-hidden": true, className: cn("absolute inset-y-0 left-0 w-2/5 bg-linear-to-r from-transparent to-transparent animate-iu-wp-shimmer motion-reduce:hidden", attention.shimmer) })) : null] }));
}
// ─── root ───────────────────────────────────────────────────────────────────
/**
 * RunWaypoints — an agent run as waypoints: header with status line, timer and stop; one progress segment per step;
 * a vertical timeline whose connector branches to each step's sub-items; an inline question when the run needs a
 * person; a stopped state with resume and start over. Controlled: everything comes in as props and every change
 * animates from the previous props (no internal progress). Reduced motion turns the animation off.
 */
export function RunWaypoints({ title, runLabel, status, elapsed, steps, expandedStepIds, onToggleStep, onStop, onResume, onStartOver, onAnswer, attentionTone = "amber", labels: labelsIn, titleAs: Title = "h3", className, }) {
    const labels = React.useMemo(() => resolveRunWaypointsLabels(labelsIn), [labelsIn]);
    const attention = ATTENTION[attentionTone];
    const titleId = useDomId("wp-title");
    const listRef = React.useRef(null);
    const [settled, setSettled] = React.useState(false);
    React.useEffect(() => {
        const id = requestAnimationFrame(() => setSettled(true));
        return () => cancelAnimationFrame(id);
    }, []);
    // Per-step open/closed chosen by the viewer; dropped when that step's status changes, so a step that finishes
    // folds itself away unless the caller controls `expandedStepIds`.
    const [overrides, setOverrides] = React.useState({});
    const statusKey = steps.map((s) => `${s.id}=${s.status}`).join("|");
    const [prevKey, setPrevKey] = React.useState(statusKey);
    if (prevKey !== statusKey) {
        setPrevKey(statusKey);
        const before = new Map(prevKey.split("|").map((p) => p.split("=")));
        const next = {};
        for (const s of steps)
            if (s.id in overrides && before.get(s.id) === s.status)
                next[s.id] = overrides[s.id];
        setOverrides(next);
    }
    const isOpen = (s) => (expandedStepIds ? expandedStepIds.includes(s.id) : (overrides[s.id] ?? OPEN_BY_DEFAULT.has(s.status)));
    const toggle = (s, open) => {
        if (!expandedStepIds)
            setOverrides((o) => ({ ...o, [s.id]: open }));
        onToggleStep?.(s.id, open);
    };
    const total = steps.length;
    let currentIndex = steps.findIndex((s) => s.status === "active" || s.status === "waiting" || s.status === "stopped" || s.status === "failed");
    if (currentIndex < 0)
        currentIndex = status === "done" ? total - 1 : Math.max(0, steps.findIndex((s) => s.status === "pending"));
    const current = steps[currentIndex];
    const n = Math.min(total, currentIndex + 1);
    const done = steps.filter((s) => s.status === "done" || s.status === "skipped").length;
    const stoppedStepId = status === "stopped" ? (steps.find((s) => s.status === "stopped")?.id ?? current?.id) : undefined;
    const line = status === "waiting"
        ? { word: labels.waitingForYou, rest: fillStep(labels.stepOf, n, total), tone: attention.text }
        : status === "stopped"
            ? { word: null, rest: fillStep(labels.stoppedAt, n, total), tone: "text-muted-foreground" }
            : status === "done"
                ? { word: labels.finished, rest: fillStep(labels.progressText, done, total), tone: "text-primary" }
                : status === "failed"
                    ? { word: null, rest: fillStep(labels.failedAt, n, total), tone: "text-destructive" }
                    : { word: null, rest: fillStep(labels.stepOf, n, total), tone: "text-muted-foreground" };
    const lineText = [line.word, line.rest].filter(Boolean).join(" · ");
    const currentWord = current ? stepWord(current, labels) : null;
    const announcement = [lineText, current && status !== "done" ? `${current.label}${currentWord ? `: ${currentWord.text}` : ""}` : null].filter(Boolean).join(". ");
    const signature = `${statusKey}#${steps.map((s) => `${(s.subItems ?? []).length}${s.question ? "q" : ""}${s.note ? "n" : ""}${s.error ? "e" : ""}`).join(",")}#${status}`;
    // Announce changes only, not the state at mount.
    const [heard, setHeard] = React.useState(announcement);
    const [changed, setChanged] = React.useState(false);
    if (heard !== announcement) {
        setHeard(announcement);
        setChanged(true);
    }
    const canStop = (status === "running" || status === "waiting") && !!onStop;
    const canResume = status === "stopped" && !!onResume;
    return (_jsx(SettledContext.Provider, { value: settled, children: _jsxs("section", { "aria-labelledby": titleId, "data-slot": "run-waypoints", "data-status": status, className: cn("flex flex-col gap-3 rounded-xl border border-border bg-card p-4 text-card-foreground", className), children: [_jsxs("header", { className: "flex items-start gap-3", children: [_jsxs("div", { className: "min-w-0 flex-1", children: [_jsx(Title, { id: titleId, className: "truncate text-[15px] leading-6 font-semibold text-foreground", children: title }), _jsxs("p", { className: "text-[13px] leading-5 text-muted-foreground", children: [runLabel ? (_jsxs(_Fragment, { children: [runLabel, _jsx("span", { "aria-hidden": true, children: " \u00B7 " })] })) : null, _jsx(Swap, { value: lineText, className: line.tone, children: lineText })] })] }), elapsed ? (_jsxs("span", { className: "pt-0.5 text-[13px] leading-5 text-muted-foreground tabular-nums", children: [_jsxs("span", { className: "sr-only", children: [labels.elapsed, " "] }), elapsed] })) : null, canStop || canResume ? (_jsx("button", { type: "button", "aria-label": canStop ? labels.stop : labels.resume, onClick: canStop ? onStop : onResume, className: cn("-mt-0.5 -mr-1 flex size-7 items-center justify-center rounded-md text-muted-foreground hover:bg-muted hover:text-foreground", focusRing), children: _jsx(Swap, { value: canStop ? "stop" : "resume", className: "flex", children: canStop ? _jsx(Square, { "aria-hidden": true, className: "size-3 fill-current" }) : _jsx(Play, { "aria-hidden": true, className: "size-3.5 fill-current" }) }) })) : null] }), _jsx("div", { role: "progressbar", "aria-label": labels.progress, "aria-valuemin": 0, "aria-valuemax": total, "aria-valuenow": done, "aria-valuetext": fillStep(labels.progressText, done, total), className: "flex gap-1", "data-slot": "run-waypoints-progress", children: steps.map((s) => (_jsx(Segment, { step: s, attention: attention }, s.id))) }), _jsxs("div", { className: "relative", children: [_jsx("ol", { ref: listRef, "aria-label": labels.steps, className: "relative z-[1] flex flex-col", children: steps.map((s, i) => (_jsx(StepItem, { step: s, current: i === currentIndex && status !== "done", open: isOpen(s), showNotice: s.id === stoppedStepId, attention: attention, labels: labels, onToggle: (open) => toggle(s, open), onAnswer: status === "stopped" ? undefined : onAnswer, onResume: onResume, onStartOver: onStartOver }, s.id))) }), _jsx(Connector, { listRef: listRef, signature: signature, attention: attention })] }), _jsx("p", { role: "status", "aria-live": "polite", className: "sr-only", children: changed ? announcement : "" })] }) }));
}
//# sourceMappingURL=run-waypoints.js.map