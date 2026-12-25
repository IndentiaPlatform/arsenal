"use client";
import { jsx as _jsx, Fragment as _Fragment, jsxs as _jsxs } from "react/jsx-runtime";
import * as React from "react";
function initialsFrom(name) {
    const parts = name.trim().split(/\s+/).filter(Boolean);
    if (parts.length === 0)
        return "?";
    if (parts.length === 1)
        return parts[0].slice(0, 2).toUpperCase();
    return `${parts[0][0] ?? ""}${parts[parts.length - 1][0] ?? ""}`.toUpperCase();
}
function isEditableTarget(target) {
    if (!(target instanceof HTMLElement))
        return false;
    const tag = target.tagName;
    return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable;
}
function ChevronIcon({ expanded }) {
    return (_jsx("svg", { xmlns: "http://www.w3.org/2000/svg", width: "16", height: "16", viewBox: "0 0 24 24", fill: "none", stroke: "currentColor", strokeWidth: "2", strokeLinecap: "round", strokeLinejoin: "round", "aria-hidden": "true", children: expanded ? _jsx("path", { d: "m15 18-6-6 6-6" }) : _jsx("path", { d: "m9 18 6-6-6-6" }) }));
}
/**
 * Shared expandable icon rail modeled after Fabrica's `#rail`.
 * Clicking the brand mark, pressing the toggle button, or pressing `[` toggles
 * between collapsed icon-only mode (with hover/focus floating labels) and
 * expanded mode (with inline labels and count pills).
 */
export function WorkbenchRail({ id = "rail", ariaLabel, brand, items, bottomItems = [], user, expanded: controlledExpanded, defaultExpanded = false, onExpandedChange, storageKey, enableShortcut = true, expandLabel = "Uitklappen", collapseLabel = "Inklappen", renderItem, renderToggle, className, }) {
    const [internalExpanded, setInternalExpanded] = React.useState(() => {
        if (controlledExpanded !== undefined)
            return controlledExpanded;
        if (storageKey && typeof window !== "undefined") {
            try {
                const stored = window.localStorage.getItem(storageKey);
                if (stored === "1")
                    return true;
                if (stored === "0")
                    return false;
            }
            catch {
                // Storage is optional in private or sandboxed environments.
            }
        }
        return defaultExpanded;
    });
    const expanded = controlledExpanded !== undefined ? controlledExpanded : internalExpanded;
    const setExpanded = React.useCallback((next) => {
        if (controlledExpanded === undefined) {
            setInternalExpanded(next);
        }
        if (storageKey && typeof window !== "undefined") {
            try {
                window.localStorage.setItem(storageKey, next ? "1" : "0");
            }
            catch {
                // Storage is optional.
            }
        }
        onExpandedChange?.(next);
    }, [controlledExpanded, onExpandedChange, storageKey]);
    const toggle = React.useCallback(() => {
        setExpanded(!expanded);
    }, [expanded, setExpanded]);
    React.useEffect(() => {
        if (!enableShortcut || typeof window === "undefined")
            return;
        const onKeyDown = (event) => {
            if (event.key === "[" &&
                !event.metaKey &&
                !event.ctrlKey &&
                !event.altKey &&
                !isEditableTarget(event.target)) {
                event.preventDefault();
                toggle();
            }
        };
        window.addEventListener("keydown", onKeyDown);
        return () => window.removeEventListener("keydown", onKeyDown);
    }, [enableShortcut, toggle]);
    const toggleActionLabel = expanded ? collapseLabel : expandLabel;
    const toggleAriaLabel = `Rail ${toggleActionLabel.toLowerCase()}`;
    const toggleTooltip = `${toggleActionLabel} ( [ )`;
    const brandTitle = `${brand.name} · ${toggleActionLabel.toLowerCase()} ( [ )`;
    const renderRailItem = (item) => {
        const badgeText = item.badge !== undefined && item.badge !== "" ? String(item.badge) : null;
        const hasDot = item.dot ?? (badgeText !== null && badgeText !== "0");
        const dataLabel = item.tooltip ?? (badgeText !== null && badgeText !== "0" ? `${item.label} · ${badgeText}` : item.label);
        const btnClass = `iu-rail-btn${item.active ? " is-active" : ""}`;
        const content = (_jsxs(_Fragment, { children: [_jsx("span", { className: "iu-rail-icon", "aria-hidden": "true", children: item.icon }), _jsx("span", { className: "iu-rail-label", children: item.label }), badgeText !== null && badgeText !== "0" ? (_jsx("span", { className: "iu-rail-count", children: badgeText })) : null, hasDot ? _jsx("span", { className: "iu-rail-dot", "aria-hidden": "true" }) : null] }));
        const node = renderItem ? (renderItem(item, { expanded, className: btnClass, dataLabel, children: content })) : item.href ? (_jsx("a", { href: item.href, className: btnClass, "data-label": dataLabel, "aria-label": item.ariaLabel ?? item.label, "aria-current": item.active ? "page" : undefined, onClick: item.onClick, children: content })) : (_jsx("button", { type: "button", className: btnClass, "data-label": dataLabel, "aria-label": item.ariaLabel ?? item.label, "aria-current": item.active ? "page" : undefined, "aria-pressed": item.pressed, onClick: item.onClick, children: content }));
        return (_jsxs(React.Fragment, { children: [item.separatorBefore ? _jsx("span", { className: "iu-rail-sep", "aria-hidden": "true" }) : null, node] }, item.id));
    };
    const toggleChildren = (_jsxs(_Fragment, { children: [_jsx("span", { className: "iu-rail-icon", "aria-hidden": "true", children: _jsx(ChevronIcon, { expanded: expanded }) }), _jsx("span", { className: "iu-rail-label", children: collapseLabel })] }));
    const toggleButton = renderToggle ? (renderToggle({
        expanded,
        onToggle: toggle,
        className: "iu-rail-btn",
        dataLabel: toggleTooltip,
        ariaLabel: toggleAriaLabel,
        children: toggleChildren,
    })) : (_jsx("button", { type: "button", className: "iu-rail-btn", "data-act": "rail", "data-label": toggleTooltip, "aria-label": toggleAriaLabel, "aria-expanded": expanded, onClick: toggle, children: toggleChildren }));
    const userBody = user ? (_jsxs(_Fragment, { children: [_jsx("span", { className: "iu-rail-avatar", "aria-hidden": "true", children: user.avatar ?? (user.initials || initialsFrom(user.name)) }), _jsx("span", { className: "iu-rail-label iu-rail-me-name", children: user.name })] })) : null;
    return (_jsxs("nav", { id: id, "data-slot": "workbench-rail", "data-expanded": expanded ? "true" : "false", "aria-label": ariaLabel, className: `iu-rail${expanded ? " is-expanded" : ""}${className ? ` ${className}` : ""}`, children: [_jsxs("div", { className: "iu-rail-logo-row", children: [_jsx("button", { type: "button", className: "iu-rail-logo", "data-act": "rail", title: brandTitle, "aria-label": brand.ariaLabel ?? toggleAriaLabel, "aria-expanded": expanded, onClick: toggle, children: brand.mark }), _jsxs("span", { className: "iu-rail-brand-text", children: [_jsx("b", { children: brand.name }), brand.subtitle ? _jsx("span", { children: brand.subtitle }) : null] })] }), _jsx("div", { className: "iu-rail-group", children: items.map(renderRailItem) }), _jsx("div", { className: "iu-rail-spacer", "aria-hidden": "true" }), _jsxs("div", { className: "iu-rail-group iu-rail-bottom", children: [bottomItems.map(renderRailItem), toggleButton, user ? (user.href ? (_jsx("a", { href: user.href, className: "iu-rail-me", "data-label": user.name, "aria-label": user.ariaLabel ?? user.name, onClick: user.onClick, children: userBody })) : user.onClick ? (_jsx("button", { type: "button", className: "iu-rail-me", "data-label": user.name, "aria-label": user.ariaLabel ?? user.name, onClick: user.onClick, children: userBody })) : (_jsx("div", { className: "iu-rail-me", "data-label": user.name, "aria-label": user.ariaLabel ?? user.name, children: userBody }))) : null] })] }));
}
//# sourceMappingURL=workbench-rail.js.map