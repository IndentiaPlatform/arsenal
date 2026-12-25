"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { useEffect, useImperativeHandle, useRef } from "react";
import { Mic, Search, Sparkles, X } from "lucide-react";
export function HeaderOmnibox({ value, onChange, onSearch, onAsk, onDictate, dictating, micSlot, placeholder = "Zoek door al uw informatie...", searchLabel = "Zoeken", askLabel = "Stel een vraag", clearLabel = "Zoekopdracht wissen", dictateLabel = "Dicteren (spraak naar tekst)", kbdHint = "⌘K", hotkey = true, autoFocus, inputRef, className, }) {
    const localRef = useRef(null);
    useImperativeHandle(inputRef, () => localRef.current, []);
    useEffect(() => {
        if (!hotkey)
            return;
        const onKey = (event) => {
            if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
                event.preventDefault();
                localRef.current?.focus();
                localRef.current?.select();
            }
        };
        window.addEventListener("keydown", onKey);
        return () => window.removeEventListener("keydown", onKey);
    }, [hotkey]);
    return (_jsxs("div", { className: ["iu-omnibox", className].filter(Boolean).join(" "), role: "search", children: [_jsx(Search, { className: "iu-omnibox__icon", size: 16, "aria-hidden": "true" }), _jsx("input", { ref: localRef, className: "iu-omnibox__input", value: value, onChange: (event) => onChange(event.target.value), onKeyDown: (event) => {
                    if (event.key !== "Enter")
                        return;
                    const submittedValue = event.currentTarget.value;
                    if (onAsk && (event.shiftKey || event.metaKey || event.ctrlKey)) {
                        event.preventDefault();
                        onAsk(submittedValue);
                    }
                    else {
                        onSearch?.(submittedValue);
                    }
                }, placeholder: placeholder, "aria-label": placeholder, autoFocus: autoFocus }), micSlot ??
                (onDictate && (_jsx("button", { type: "button", className: "iu-omnibox__mic", "aria-label": dictateLabel, title: dictateLabel, "aria-pressed": dictating ?? false, onClick: onDictate, children: _jsx(Mic, { size: 16, "aria-hidden": "true" }) }))), value && (_jsx("button", { type: "button", className: "iu-omnibox__clear", "aria-label": clearLabel, title: clearLabel, onMouseDown: (event) => event.preventDefault(), onClick: () => {
                    onChange("");
                    localRef.current?.focus();
                }, children: _jsx(X, { size: 14, "aria-hidden": "true" }) })), kbdHint !== null && (_jsx("span", { className: "iu-omnibox__kbd", "aria-hidden": "true", children: kbdHint })), (onSearch || onAsk) && (_jsxs("div", { className: "iu-omnibox__actions", children: [onSearch && (_jsxs("button", { type: "button", className: "iu-omnibox__btn iu-omnibox__btn--search", "aria-label": searchLabel, onClick: () => onSearch(localRef.current?.value ?? value), children: [_jsx(Search, { size: 13, "aria-hidden": "true" }), _jsx("span", { className: "iu-omnibox__btn-label", children: searchLabel })] })), onAsk && (_jsxs("button", { type: "button", className: "iu-omnibox__btn iu-omnibox__btn--ask", "aria-label": askLabel, onClick: () => onAsk(localRef.current?.value ?? value), children: [_jsx(Sparkles, { size: 13, "aria-hidden": "true" }), _jsx("span", { className: "iu-omnibox__btn-label", children: askLabel })] }))] }))] }));
}
//# sourceMappingURL=header-omnibox.js.map