"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import { useState } from "react";
import { AlertTriangle, ArrowLeft, Check, Send, X } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Badge } from "../../primitives/badge.js";
import { Button } from "../../primitives/button.js";
import { Textarea } from "../../primitives/textarea.js";
const DEFAULTS = {
    back: "Back",
    fact: "Fact",
    noFacts: "No fact triples available.",
    provenance: "Provenance & lineage",
    sourceSystem: "Source system",
    sourceDocument: "Source document",
    proposedBy: "Proposed by",
    onBehalfOf: "On behalf of",
    proposedAt: "Proposed at",
    confidence: "confidence",
    decision: "Decision",
    awaiting: "This fact is awaiting your decision.",
    highRisk: "always human",
    accept: "Accept",
    reject: "Reject",
    status: "Status",
    decidedBy: "Decided by",
    result: "Result",
    conflictTitle: "Conflicting information",
    conflictExisting: "Existing fact",
    keepThis: "Keep this",
    keepOther: "Keep the other",
    clarifyHint: "Or clarify in text — it gets re-processed to resolve the conflict:",
    clarifyPlaceholder: "e.g. that was a mistake, it is actually…",
    clarifySend: "Clarify",
    rejectedAsk: "Rejected. What is wrong? This is re-processed as a new fact.",
    correctPlaceholder: "e.g. the correct department is…",
    correctSend: "Submit as new fact",
    correctSkip: "Skip",
    suggestionsTitle: "Suggestions (click to use):",
    suggestionsLoading: "Generating suggestions…",
};
function statusClass(status) {
    if (status === "accepted")
        return "bg-chart-1/15 text-chart-1";
    if (status === "rejected")
        return "bg-destructive/15 text-destructive";
    return "bg-chart-4/15 text-chart-4";
}
function Row({ label, value, mono, children, }) {
    if (children == null && !value)
        return null;
    return (_jsxs("div", { className: "flex flex-col gap-0.5 border-b border-border/60 py-2 last:border-0 sm:flex-row sm:gap-4", children: [_jsx("dt", { className: "w-44 shrink-0 text-sm text-muted-foreground", children: label }), _jsx("dd", { className: cn("min-w-0 break-words text-sm text-foreground", mono && "font-mono text-xs break-all"), children: children ?? value })] }));
}
function Section({ title, children }) {
    return (_jsxs("section", { className: "rounded-lg border border-border bg-card p-4", children: [_jsx("h2", { className: "mb-1 text-sm font-semibold", children: title }), children] }));
}
/**
 * NotificationDetail — presentational provenance/lineage view for one personal-KG
 * proposal: the asserted fact, its source document + system, confidence,
 * who/when/via, and the decision (Accept/Reject when pending, decided-by/result
 * otherwise). App-agnostic: navigation + decisions arrive via callbacks.
 */
export function NotificationDetail({ data, labels, onBack, onAccept, onReject, onKeepThis, onKeepOther, onClarify, onCorrect, onOpenSource, suggestions, suggestionsLoading = false, busy = false, className, }) {
    const t = { ...DEFAULTS, ...labels };
    const [rejected, setRejected] = useState(false);
    const [correction, setCorrection] = useState("");
    const pending = data.status === "proposed";
    const [clarify, setClarify] = useState("");
    return (_jsxs("div", { className: cn("mx-auto w-full max-w-3xl", className), children: [onBack ? (_jsxs("button", { type: "button", onClick: onBack, className: "mb-4 inline-flex items-center gap-1.5 text-sm text-muted-foreground hover:text-foreground", children: [_jsx(ArrowLeft, { className: "size-4" }), " ", t.back] })) : null, _jsxs("div", { className: "mb-5", children: [_jsx("h1", { className: "text-xl font-semibold", children: data.claim }), _jsxs("div", { className: "mt-2 flex flex-wrap items-center gap-2", children: [data.factClass ? (_jsx(Badge, { variant: "secondary", className: "px-2 py-0.5 font-mono text-xs", children: data.factClass })) : null, _jsx("span", { className: cn("rounded-full px-2 py-0.5 text-xs font-medium", statusClass(data.status)), children: data.statusLabel }), data.confidence != null ? (_jsxs("span", { className: "text-xs text-muted-foreground", children: [t.confidence, " ", Math.round(data.confidence * 100), "%"] })) : null] })] }), data.conflict ? (_jsxs("div", { className: "mb-5 rounded-lg border-2 border-destructive/40 bg-destructive/5 p-4", children: [_jsxs("div", { className: "flex items-center gap-2 text-destructive", children: [_jsx(AlertTriangle, { className: "size-4" }), _jsx("h2", { className: "text-sm font-semibold", children: t.conflictTitle })] }), _jsx("p", { className: "mt-1.5 text-sm text-foreground", children: data.conflict.reason }), data.conflict.otherValue ? (_jsxs("p", { className: "mt-1 text-sm text-muted-foreground", children: [t.conflictExisting, ":", " ", _jsx("span", { className: "font-medium text-foreground", children: data.conflict.otherValue })] })) : null, _jsxs("div", { className: "mt-3 flex flex-wrap gap-2", children: [_jsxs(Button, { variant: "default", disabled: busy, onClick: onKeepThis, children: [_jsx(Check, { className: "size-4" }), " ", t.keepThis] }), _jsxs(Button, { variant: "outline", disabled: busy, onClick: onKeepOther, children: [_jsx(X, { className: "size-4" }), " ", t.keepOther] })] }), onClarify ? (_jsxs("div", { className: "mt-3 border-t border-destructive/20 pt-3", children: [_jsx("p", { className: "mb-1.5 text-xs text-muted-foreground", children: t.clarifyHint }), _jsx(Textarea, { value: clarify, onChange: (e) => setClarify(e.target.value), rows: 2, placeholder: t.clarifyPlaceholder, disabled: busy, className: "resize-y" }), _jsx("div", { className: "mt-2 flex justify-end", children: _jsxs(Button, { size: "sm", variant: "secondary", disabled: busy || !clarify.trim(), onClick: () => {
                                        onClarify(clarify.trim());
                                        setClarify("");
                                    }, children: [_jsx(Send, { className: "size-3.5" }), " ", t.clarifySend] }) })] })) : null] })) : null, _jsxs("div", { className: "flex flex-col gap-5", children: [_jsx(Section, { title: t.fact, children: data.facts.length === 0 ? (_jsx("p", { className: "text-sm text-muted-foreground", children: t.noFacts })) : (_jsx("ul", { className: "space-y-1", children: data.facts.map((f, i) => (_jsxs("li", { className: "flex flex-wrap items-baseline gap-x-2 text-sm", children: [_jsx("span", { className: "font-mono text-xs text-muted-foreground", children: f.predicate }), _jsx("span", { className: "text-muted-foreground", children: "\u2192" }), _jsx("span", { className: f.objectIsIri ? "font-mono text-xs" : "font-medium", children: f.object })] }, i))) })) }), _jsx(Section, { title: t.provenance, children: _jsxs("dl", { children: [_jsx(Row, { label: t.sourceSystem, value: data.sourceSystem }), _jsx(Row, { label: t.sourceDocument, mono: true, children: data.sourceRef ? (onOpenSource ? (_jsx("button", { type: "button", onClick: () => onOpenSource(data.sourceRef), className: "break-all text-left text-[var(--iu-teal-700,#0f766e)] hover:underline", children: data.sourceRef })) : (data.sourceRef)) : null }), _jsx(Row, { label: t.proposedBy, value: data.proposedBy }), _jsx(Row, { label: t.onBehalfOf, value: data.onBehalfOf }), _jsx(Row, { label: t.proposedAt, value: data.proposedAt })] }) }), _jsx(Section, { title: t.decision, children: pending ? (rejected ? (_jsxs(_Fragment, { children: [_jsx("p", { className: "mb-1.5 text-sm text-muted-foreground", children: t.rejectedAsk }), suggestionsLoading ? (_jsx("p", { className: "mb-2 text-xs text-muted-foreground", children: t.suggestionsLoading })) : suggestions && suggestions.length ? (_jsxs("div", { className: "mb-2", children: [_jsx("p", { className: "mb-1 text-xs text-muted-foreground", children: t.suggestionsTitle }), _jsx("div", { className: "flex flex-col gap-1.5", children: suggestions.map((s, i) => (_jsx("button", { type: "button", disabled: busy, onClick: () => setCorrection(s), className: "rounded-md border border-border bg-muted/40 px-2.5 py-1.5 text-left text-xs text-foreground transition-colors hover:bg-muted", children: s }, i))) })] })) : null, _jsx(Textarea, { value: correction, onChange: (e) => setCorrection(e.target.value), rows: 2, placeholder: t.correctPlaceholder, disabled: busy, className: "resize-y", autoFocus: true }), _jsxs("div", { className: "mt-2 flex items-center justify-end gap-2", children: [_jsx(Button, { variant: "ghost", size: "sm", disabled: busy, onClick: () => onCorrect?.(""), children: t.correctSkip }), _jsxs(Button, { variant: "default", size: "sm", disabled: busy || !correction.trim(), onClick: () => onCorrect?.(correction.trim()), children: [_jsx(Send, { className: "size-3.5" }), " ", t.correctSend] })] })] })) : (_jsxs(_Fragment, { children: [_jsxs("p", { className: "mb-3 text-sm text-muted-foreground", children: [t.awaiting, data.highRisk ? (_jsx("span", { className: "ml-1 rounded bg-chart-4/15 px-1.5 py-0.5 text-[10px] font-medium text-chart-4", children: t.highRisk })) : null] }), _jsxs("div", { className: "flex gap-2", children: [_jsxs(Button, { variant: "default", disabled: busy, onClick: onAccept, children: [_jsx(Check, { className: "size-4" }), " ", t.accept] }), _jsxs(Button, { variant: "outline", disabled: busy, onClick: () => {
                                                onReject?.();
                                                setRejected(true);
                                            }, children: [_jsx(X, { className: "size-4" }), " ", t.reject] })] })] }))) : (_jsxs("dl", { children: [_jsx(Row, { label: t.status, value: data.statusLabel }), _jsx(Row, { label: t.decidedBy, value: data.acceptedBy }), _jsx(Row, { label: t.result, value: data.result, mono: true })] })) })] })] }));
}
//# sourceMappingURL=notification-detail.js.map