"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { Clock } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Avatar, AvatarFallback, AvatarImage } from "../../primitives/avatar.js";
import { Badge } from "../../primitives/badge.js";
import { Button } from "../../primitives/button.js";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle, } from "../../primitives/dialog.js";
/**
 * C029 ConfirmAssignmentModal — bevestigingsdialoog voor een technician/agent-
 * toewijzing: assignee-kop met avatar en rol, tijdvenster + duur, tech-history
 * bewijsstatistieken en een AI-recommendation-blok met WHO/URGENCY/APPROACH,
 * naar de Unlimited Service Group dispatch "Confirm Assignment" voor Marcus R.
 * (ref screenshot 042).
 */
export function ConfirmAssignmentModal({ open, onOpenChange, title = "Confirm Assignment", assignee, timeWindow, duration, evidence = [], evidenceTitle = "Tech history", recommendation = [], recommendationTitle = "AI recommendation", confirmLabel = "Confirm", cancelLabel = "Cancel", onConfirm, onCancel, className, }) {
    return (_jsx(Dialog, { open: open, onOpenChange: onOpenChange, children: _jsxs(DialogContent, { className: cn("max-w-lg gap-0 p-0", className), children: [_jsx(DialogHeader, { className: "border-b border-border px-4 py-3", children: _jsx(DialogTitle, { className: "text-sm font-semibold", children: title }) }), _jsxs("div", { className: "max-h-[70vh] overflow-y-auto px-4 py-3", children: [_jsxs("div", { className: "flex items-start justify-between gap-3", children: [_jsxs("div", { className: "flex items-center gap-2.5", children: [_jsxs(Avatar, { className: "size-8 border border-border", children: [assignee.avatarUrl ? _jsx(AvatarImage, { src: assignee.avatarUrl, alt: "" }) : null, _jsx(AvatarFallback, { className: "text-xs", children: assignee.initials ?? assignee.name.slice(0, 2).toUpperCase() })] }), _jsxs("div", { className: "flex flex-col", children: [_jsx("span", { className: "text-sm font-semibold text-foreground", children: assignee.name }), timeWindow || duration ? (_jsxs("span", { className: "flex items-center gap-1 text-xs text-muted-foreground", children: [_jsx(Clock, { className: "size-3", "aria-hidden": true }), timeWindow, duration ? _jsx("span", { className: "font-semibold text-foreground", children: duration }) : null] })) : null] })] }), assignee.role ? _jsx(Badge, { variant: "outline", children: assignee.role }) : null] }), evidence.length > 0 ? (_jsxs("div", { className: "mt-3 rounded-md bg-muted/50 px-3 py-2.5", children: [_jsx("p", { className: "text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: evidenceTitle }), _jsx("dl", { className: "mt-2 grid grid-cols-3 gap-x-3 gap-y-2.5", children: evidence.map((item) => (_jsxs("div", { className: "flex flex-col", children: [_jsx("dd", { className: "text-sm font-semibold text-foreground", children: item.value }), _jsx("dt", { className: "text-xs text-muted-foreground", children: item.label })] }, item.label))) })] })) : null, recommendation.length > 0 ? (_jsxs("div", { className: "mt-3 rounded-md border-l-2 border-primary bg-accent/40 px-3 py-2.5", children: [_jsx("p", { className: "text-[10px] font-semibold uppercase tracking-widest text-primary", children: recommendationTitle }), _jsx("div", { className: "mt-2 flex flex-col gap-2.5", children: recommendation.map((section) => (_jsxs("div", { children: [_jsx("p", { className: "text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: section.label }), _jsx("p", { className: "mt-0.5 text-xs leading-relaxed text-foreground", children: section.text })] }, section.label))) })] })) : null] }), _jsxs(DialogFooter, { className: "border-t border-border px-4 py-3", children: [_jsx(Button, { variant: "ghost", size: "sm", onClick: () => {
                                onCancel?.();
                                onOpenChange?.(false);
                            }, children: cancelLabel }), _jsx(Button, { size: "sm", onClick: onConfirm, children: confirmLabel })] })] }) }));
}
//# sourceMappingURL=confirm-assignment-modal.js.map