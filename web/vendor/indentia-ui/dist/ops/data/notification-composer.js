"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { useState } from "react";
import { Send } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Button } from "../../primitives/button.js";
import { Textarea } from "../../primitives/textarea.js";
/**
 * NotificationComposer — a free-text ingest box. The consumer wires `onSubmit`
 * to its observation pipeline (text → observation → extraction → proposal);
 * this component only owns the input. ⌘/Ctrl+Enter submits.
 */
export function NotificationComposer({ onSubmit, busy = false, title = "Ingest text", hint, placeholder = "Paste or type an observation…", submitLabel = "Ingest", resultText, className, }) {
    const [text, setText] = useState("");
    const canSubmit = text.trim().length > 0 && !busy;
    const submit = () => {
        if (!canSubmit)
            return;
        onSubmit(text.trim());
        setText("");
    };
    return (_jsxs("div", { className: cn("rounded-lg border border-border bg-card p-4", className), children: [_jsx("h2", { className: "mb-1 text-sm font-semibold", children: title }), hint ? _jsx("p", { className: "mb-2 text-xs text-muted-foreground", children: hint }) : null, _jsx(Textarea, { value: text, onChange: (e) => setText(e.target.value), onKeyDown: (e) => {
                    if ((e.metaKey || e.ctrlKey) && e.key === "Enter")
                        submit();
                }, placeholder: placeholder, rows: 3, disabled: busy, className: "resize-y" }), _jsxs("div", { className: "mt-2 flex items-center justify-between gap-3", children: [_jsx("span", { className: "min-w-0 truncate text-xs text-muted-foreground", children: resultText ?? "" }), _jsxs(Button, { onClick: submit, disabled: !canSubmit, children: [_jsx(Send, { className: "size-4" }), " ", submitLabel] })] })] }));
}
//# sourceMappingURL=notification-composer.js.map