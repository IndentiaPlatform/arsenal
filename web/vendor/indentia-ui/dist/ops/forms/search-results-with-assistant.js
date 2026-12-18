"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import * as React from "react";
import { Bot, SendHorizontal } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Avatar, AvatarFallback, AvatarImage } from "../../primitives/avatar.js";
import { Button } from "../../primitives/button.js";
import { Input } from "../../primitives/input.js";
/**
 * C052 SearchResultsWithAssistant — compositie van zoekkop, resultatentabel en
 * assistent-disambiguatieblok (avatar, vraag, antwoordknoppen, vrije invoer,
 * Skip/Skip all) naar PartsIQ/PARTner: "Which type of top plate are you
 * looking for?" onder de "top plate"-resultaten (ref screenshot 039).
 */
export function SearchResultsWithAssistant({ searchHeader, results, assistantName, assistantAvatarUrl, question, options, onAnswer, onSkip, onSkipAll, freeTextPlaceholder = "Type your own response…", skipLabel = "Skip", skipAllLabel = "Skip all", className, }) {
    const [freeText, setFreeText] = React.useState("");
    const submitFreeText = () => {
        const text = freeText.trim();
        if (!text)
            return;
        onAnswer?.({ freeText: text });
        setFreeText("");
    };
    return (_jsxs("div", { className: cn("flex flex-col gap-4", className), children: [searchHeader, results, _jsxs("div", { className: "flex items-start gap-3", children: [_jsxs(Avatar, { className: "mt-1 size-9 border border-border", children: [assistantAvatarUrl ? _jsx(AvatarImage, { src: assistantAvatarUrl, alt: "" }) : null, _jsx(AvatarFallback, { children: _jsx(Bot, { className: "size-4", "aria-hidden": true }) })] }), _jsxs("div", { className: "min-w-0 flex-1 rounded-md border border-border bg-card px-4 py-3", children: [_jsxs("div", { className: "flex items-start justify-between gap-3", children: [_jsxs("div", { className: "min-w-0", children: [_jsx("p", { className: "text-[10px] font-semibold uppercase tracking-widest text-muted-foreground", children: assistantName }), _jsx("p", { className: "mt-1 text-sm font-medium text-foreground", children: question })] }), _jsxs("div", { className: "flex shrink-0 items-center gap-3 text-xs", children: [_jsx("button", { type: "button", onClick: onSkip, className: "text-muted-foreground underline-offset-2 hover:text-foreground hover:underline", children: skipLabel }), _jsx("button", { type: "button", onClick: onSkipAll, className: "text-muted-foreground underline-offset-2 hover:text-foreground hover:underline", children: skipAllLabel })] })] }), _jsx("div", { className: "mt-3 flex flex-col gap-1.5", children: options.map((option) => (_jsx("button", { type: "button", onClick: () => onAnswer?.({ optionId: option.id }), className: "rounded-md border border-border bg-background px-3 py-2 text-left text-sm text-foreground transition-colors hover:border-ring hover:bg-accent/50", children: option.label }, option.id))) }), _jsxs("div", { className: "mt-2 flex items-center gap-2", children: [_jsx(Input, { value: freeText, placeholder: freeTextPlaceholder, onChange: (event) => setFreeText(event.target.value), onKeyDown: (event) => {
                                            if (event.key === "Enter")
                                                submitFreeText();
                                        }, className: "h-9 text-sm" }), _jsx(Button, { size: "icon-sm", variant: "outline", "aria-label": "Send response", disabled: !freeText.trim(), onClick: submitFreeText, children: _jsx(SendHorizontal, { "aria-hidden": true }) })] })] })] })] }));
}
//# sourceMappingURL=search-results-with-assistant.js.map