"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { AlertTriangle, RefreshCw } from "lucide-react";
import { useEffect, useId, useRef } from "react";
const DEFAULT_TITLE = "IndentiaDB is niet beschikbaar";
const DEFAULT_DESCRIPTION = "De database is momenteel onbereikbaar. Sommige functies zijn tijdelijk uitgeschakeld. Probeer het over enkele ogenblikken opnieuw.";
const DEFAULT_RETRY = "Opnieuw proberen";
const DEFAULT_RETRYING = "Opnieuw verbinden…";
/**
 * Blocking overlay for when IndentiaGraph / IndentiaDB is unreachable.
 *
 * Place inside a `position: relative` main/content shell — the overlay uses
 * `position: absolute; inset: 0` so the app header (outside that shell) stays
 * fully interactive (launcher, nav, user menu).
 *
 * Provenance: generalised from enterprise-search `GraphUnavailableModal`.
 */
export function ServiceUnavailableOverlay({ open = true, title = DEFAULT_TITLE, description = DEFAULT_DESCRIPTION, retryLabel = DEFAULT_RETRY, retryingLabel = DEFAULT_RETRYING, onRetry, retrying = false, className, }) {
    const uid = useId().replace(/:/g, "");
    const dialogRef = useRef(null);
    // Verplaats focus naar de dialog zodra de overlay zichtbaar wordt
    // (alertdialog + aria-modal vereist dat focus binnen de dialog komt).
    useEffect(() => {
        if (open)
            dialogRef.current?.focus();
    }, [open]);
    if (!open)
        return null;
    const rootClass = ["iu-service-unavailable", className].filter(Boolean).join(" ");
    // Keydown-gebaseerde focus trap: Tab/Shift+Tab blijven binnen de overlay;
    // zonder focusbare elementen blijft focus op de dialog zelf.
    const onKeyDown = (event) => {
        if (event.key !== "Tab")
            return;
        const root = dialogRef.current;
        if (!root)
            return;
        const focusables = Array.from(root.querySelectorAll('a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'));
        if (focusables.length === 0) {
            event.preventDefault();
            root.focus();
            return;
        }
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        const current = document.activeElement;
        if (event.shiftKey) {
            if (current === first || current === root) {
                event.preventDefault();
                last?.focus();
            }
        }
        else if (current === last) {
            event.preventDefault();
            first?.focus();
        }
    };
    return (_jsx("div", { className: rootClass, role: "alertdialog", "aria-modal": "true", "aria-labelledby": `${uid}-title`, "aria-describedby": `${uid}-text`, ref: dialogRef, tabIndex: -1, onKeyDown: onKeyDown, children: _jsxs("div", { className: "iu-service-unavailable__card", children: [_jsx("div", { className: "iu-service-unavailable__icon", "aria-hidden": "true", children: _jsx(AlertTriangle, { size: 28 }) }), _jsx("h2", { id: `${uid}-title`, className: "iu-service-unavailable__title", children: title }), _jsx("p", { id: `${uid}-text`, className: "iu-service-unavailable__text", children: description }), onRetry ? (_jsxs("button", { type: "button", className: "iu-service-unavailable__retry", onClick: onRetry, disabled: retrying, children: [_jsx(RefreshCw, { size: 15, className: retrying ? "iu-service-unavailable__spin" : undefined, "aria-hidden": "true" }), retrying ? retryingLabel : retryLabel] })) : null] }) }));
}
//# sourceMappingURL=service-unavailable-overlay.js.map