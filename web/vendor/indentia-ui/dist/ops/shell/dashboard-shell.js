/*
 * Adapted from ObsidianUI's Dashboard Shell.
 * Source: https://github.com/Atharvsinh-codez/ObsidianUI/blob/main/src/components/block/dashboard-shell.tsx
 * Documentation: https://github.com/Atharvsinh-codez/ObsidianUI/blob/main/src/content/dashboard-shell.mdx
 * Adaptation for @indentia/ui: library primitives, semantic tokens, native ARIA
 * tabs, and CSS-only motion; no application data or framework dependencies.
 *
 * MIT License
 *
 * Copyright (c) 2026 ObsidianUI
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */
"use client";
import { jsx as _jsx, Fragment as _Fragment, jsxs as _jsxs } from "react/jsx-runtime";
import { ChevronDown, Menu, X } from "lucide-react";
import * as React from "react";
import { cn } from "../../lib/utils.js";
import { AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, } from "../../primitives/alert-dialog.js";
import { Button } from "../../primitives/button.js";
import { DropdownMenu, DropdownMenuContent, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuTrigger, } from "../../primitives/dropdown-menu.js";
const DRAWER_BREAKPOINT_PX = 672;
const SIDEBAR_RESIZE_STEP = 10;
const dashboardButtonVariants = {
    primary: "default",
    secondary: "secondary",
    muted: "secondary",
    ghost: "ghost",
    danger: "destructive",
};
const dashboardButtonSizes = {
    sm: "sm",
    md: "default",
    icon: "icon-sm",
};
/** A shell-aligned button backed by the library's existing Button primitive. */
export function DashboardButton({ variant = "secondary", size = "sm", className, type = "button", ...props }) {
    return (_jsx(Button, { type: type, variant: dashboardButtonVariants[variant], size: dashboardButtonSizes[size], "data-dashboard-variant": variant, "data-dashboard-size": size, className: cn("iu-dashboard-shell__button", `iu-dashboard-shell__button--${variant}`, className), ...props }));
}
/** A single-choice filter that closes after selection. */
export function DashboardFilterMenu({ label, value, options, onValueChange, align = "start", className, }) {
    const [open, setOpen] = React.useState(false);
    const currentLabel = options.find((option) => option.value === value)?.label ?? value;
    return (_jsxs(DropdownMenu, { open: open, onOpenChange: setOpen, children: [_jsx(DropdownMenuTrigger, { asChild: true, children: _jsxs(DashboardButton, { variant: "secondary", size: "sm", "aria-label": label ? `${label}: ${currentLabel}` : currentLabel, className: cn("iu-dashboard-shell__filter-trigger", className), children: [label ? (_jsxs(_Fragment, { children: [_jsx("span", { className: "iu-dashboard-shell__filter-label", children: label }), _jsx("span", { "aria-hidden": "true", className: "iu-dashboard-shell__filter-divider" })] })) : null, _jsxs("span", { className: "iu-dashboard-shell__filter-value", children: [currentLabel, _jsx(ChevronDown, { "aria-hidden": "true" })] })] }) }), _jsxs(DropdownMenuContent, { align: align, className: "iu-dashboard-shell__menu", children: [label ? _jsx(DropdownMenuLabel, { children: label }) : null, _jsx(DropdownMenuRadioGroup, { "aria-label": label ?? "Filter options", value: value, onValueChange: (nextValue) => {
                            onValueChange(nextValue);
                            setOpen(false);
                        }, children: options.map((option) => (_jsx(DropdownMenuRadioItem, { value: option.value, className: "iu-dashboard-shell__menu-radio-item", children: option.label }, option.value))) })] })] }));
}
/** A controlled confirmation dialog with a safe, Cancel-first focus order. */
export function DashboardConfirmDialog({ open, onOpenChange, title, description, confirmLabel = "Confirm", cancelLabel = "Cancel", tone = "default", onConfirm, onCancel, className, }) {
    const cancelRef = React.useRef(null);
    return (_jsx(AlertDialog, { open: open, onOpenChange: onOpenChange, children: _jsxs(AlertDialogContent, { className: cn("iu-dashboard-shell__dialog", className), onOpenAutoFocus: (event) => {
                event.preventDefault();
                cancelRef.current?.focus();
            }, children: [_jsxs(AlertDialogHeader, { className: "iu-dashboard-shell__dialog-header", children: [_jsx(AlertDialogTitle, { children: title }), description !== undefined ? (_jsx(AlertDialogDescription, { children: description })) : (_jsx(AlertDialogDescription, { className: "iu-sr-only", children: title }))] }), _jsxs(AlertDialogFooter, { children: [_jsx(AlertDialogCancel, { ref: cancelRef, variant: "secondary", size: "sm", className: "iu-dashboard-shell__dialog-cancel", onClick: onCancel, children: cancelLabel }), _jsx(AlertDialogAction, { variant: tone === "danger" ? "destructive" : "default", size: "sm", className: "iu-dashboard-shell__dialog-confirm", "data-tone": tone, onClick: onConfirm, children: confirmLabel })] })] }) }));
}
function useControllableState(value, defaultValue, onChange) {
    const [uncontrolledValue, setUncontrolledValue] = React.useState(defaultValue);
    const isControlled = value !== undefined;
    const setValue = React.useCallback((nextValue) => {
        if (!isControlled)
            setUncontrolledValue(nextValue);
        onChange?.(nextValue);
    }, [isControlled, onChange]);
    return [isControlled ? value : uncontrolledValue, setValue];
}
const ShellLinkContext = React.createContext("a");
function SidebarContent({ brand, navigation, secondaryNavigation, footer, activeItemId, navigationLabel, onSelect, onClose, closeButtonRef, }) {
    return (_jsxs("div", { className: "iu-dashboard-shell__sidebar-content", children: [_jsxs("div", { className: "iu-dashboard-shell__brand", children: [brand.logo ? _jsx("span", { className: "iu-dashboard-shell__brand-logo", children: brand.logo }) : null, _jsxs("div", { className: "iu-dashboard-shell__brand-copy", children: [_jsx("span", { className: "iu-dashboard-shell__brand-name", children: brand.name }), brand.description ? (_jsx("span", { className: "iu-dashboard-shell__brand-description", children: brand.description })) : null] }), onClose ? (_jsx(DashboardButton, { ref: closeButtonRef, variant: "ghost", size: "icon", "aria-label": "Close navigation", className: "iu-dashboard-shell__drawer-close", onClick: onClose, children: _jsx(X, { "aria-hidden": "true" }) })) : null] }), _jsx("nav", { "aria-label": navigationLabel, className: "iu-dashboard-shell__navigation", children: navigation.map((section) => (_jsx(NavSection, { title: section.title, items: section.items, activeItemId: activeItemId, onSelect: onSelect }, section.id))) }), secondaryNavigation?.length ? (_jsx("div", { className: "iu-dashboard-shell__secondary-navigation", children: _jsx(NavSection, { items: secondaryNavigation, activeItemId: activeItemId, onSelect: onSelect, quiet: true }) })) : null, footer ? _jsx("div", { className: "iu-dashboard-shell__sidebar-footer", children: footer }) : null] }));
}
function NavSection({ title, items, activeItemId, onSelect, quiet = false }) {
    const titleId = React.useId();
    return (_jsxs("div", { className: cn("iu-dashboard-shell__nav-section", quiet && "iu-dashboard-shell__nav-section--quiet"), children: [title ? (_jsx("span", { id: titleId, className: "iu-dashboard-shell__nav-title", children: title })) : null, _jsx("ul", { "aria-labelledby": title ? titleId : undefined, className: "iu-dashboard-shell__nav-list", children: items.map((item) => (_jsx(NavItem, { item: item, active: item.id === activeItemId, quiet: quiet, onSelect: onSelect }, item.id))) })] }));
}
function NavItem({ item, active, quiet, onSelect, }) {
    const LinkComponent = React.useContext(ShellLinkContext);
    const Icon = item.icon;
    const className = cn("iu-dashboard-shell__nav-item", quiet && "iu-dashboard-shell__nav-item--quiet");
    const content = (_jsxs(_Fragment, { children: [Icon ? (_jsx(Icon, { "aria-hidden": "true", className: "iu-dashboard-shell__nav-icon" })) : item.color ? (_jsx("span", { "aria-hidden": "true", className: "iu-dashboard-shell__nav-color-wrap", children: _jsx("span", { className: "iu-dashboard-shell__nav-color", style: { backgroundColor: item.color } }) })) : null, _jsx("span", { className: "iu-dashboard-shell__nav-label", children: item.label }), item.count !== undefined ? _jsx("span", { className: "iu-dashboard-shell__nav-count", children: item.count }) : null] }));
    const sharedProps = {
        className,
        "data-active": active,
        "aria-current": active ? "page" : undefined,
        onClick: () => onSelect(item.id),
    };
    return (_jsx("li", { className: "iu-dashboard-shell__nav-list-item", children: item.href ? (React.createElement(LinkComponent, { href: item.href, ...sharedProps }, content)) : (_jsx("button", { type: "button", ...sharedProps, children: content })) }));
}
function trapDrawerFocus(event) {
    const focusable = Array.from(event.currentTarget.querySelectorAll('a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'));
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (!first || !last)
        return;
    if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
    }
    else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
    }
}
/**
 * Responsive dashboard frame with grouped navigation, resizable sidebar,
 * persistent tab content, a fixed toolbar region, and a compact drawer.
 */
export function DashboardShell({ brand, navigation, secondaryNavigation, sidebarFooter, activeItemId, defaultActiveItemId, onActiveItemChange, title, headingLevel = 1, status, statusTone = "success", headerActions, tabs, tab, defaultTab, onTabChange, filters, toolbarActions, children, sidebarWidth, defaultSidebarWidth = 200, onSidebarWidthChange, minSidebarWidth = 180, maxSidebarWidth = 400, navigationLabel = "Navigation", linkComponent = "a", className, style, ...props }) {
    const uid = React.useId();
    const titleId = `${uid}-title`;
    const sidebarId = `${uid}-sidebar`;
    const drawerId = `${uid}-drawer`;
    const tabPanelId = `${uid}-tab-panel`;
    const rootRef = React.useRef(null);
    const menuButtonRef = React.useRef(null);
    const closeButtonRef = React.useRef(null);
    const restoreFocusOnClose = React.useRef(false);
    const drag = React.useRef(null);
    const tabRefs = React.useRef([]);
    const firstNavigationItem = navigation[0]?.items[0]?.id;
    const [activeItem, setActiveItem] = useControllableState(activeItemId, defaultActiveItemId ?? firstNavigationItem, onActiveItemChange);
    const [activeTab, setActiveTab] = useControllableState(tab, defaultTab ?? tabs?.[0]?.value ?? "", onTabChange);
    const [committedWidth, setCommittedWidth] = useControllableState(sidebarWidth, defaultSidebarWidth, onSidebarWidthChange);
    const [dragWidth, setDragWidth] = React.useState(null);
    const [isDrawerOpen, setIsDrawerOpen] = React.useState(false);
    const minimumWidth = Math.min(minSidebarWidth, maxSidebarWidth);
    const maximumWidth = Math.max(minSidebarWidth, maxSidebarWidth);
    const clampWidth = (nextWidth) => Math.round(Math.min(maximumWidth, Math.max(minimumWidth, nextWidth)));
    const width = clampWidth(dragWidth ?? committedWidth);
    const rootStyle = {
        ...style,
        "--iu-dashboard-shell-sidebar-width": `${width}px`,
    };
    const commitWidth = (nextWidth) => {
        const clamped = clampWidth(nextWidth);
        if (clamped !== committedWidth)
            setCommittedWidth(clamped);
    };
    const closeDrawer = React.useCallback(() => {
        restoreFocusOnClose.current = true;
        setIsDrawerOpen(false);
    }, []);
    const openDrawer = () => {
        restoreFocusOnClose.current = true;
        setIsDrawerOpen(true);
    };
    React.useEffect(() => {
        if (isDrawerOpen) {
            closeButtonRef.current?.focus();
        }
        else if (restoreFocusOnClose.current) {
            restoreFocusOnClose.current = false;
            menuButtonRef.current?.focus();
        }
    }, [isDrawerOpen]);
    // CSS container queries provide the visual fallback. When ResizeObserver is
    // available, also close the modal drawer as its container becomes docked.
    React.useEffect(() => {
        const root = rootRef.current;
        if (!root || typeof ResizeObserver === "undefined")
            return;
        const observer = new ResizeObserver((entries) => {
            const entry = entries[0];
            if (entry && entry.contentRect.width >= DRAWER_BREAKPOINT_PX) {
                restoreFocusOnClose.current = false;
                setIsDrawerOpen(false);
            }
        });
        observer.observe(root);
        return () => observer.disconnect();
    }, []);
    const selectItemFromDrawer = (id) => {
        setActiveItem(id);
        closeDrawer();
    };
    const handleResizeStart = (event) => {
        if (event.button !== 0)
            return;
        event.preventDefault();
        event.currentTarget.setPointerCapture?.(event.pointerId);
        drag.current = { startX: event.clientX, startWidth: width, width };
        setDragWidth(width);
    };
    const handleResizeMove = (event) => {
        if (!drag.current)
            return;
        const nextWidth = clampWidth(drag.current.startWidth + event.clientX - drag.current.startX);
        drag.current.width = nextWidth;
        setDragWidth(nextWidth);
    };
    const handleResizeEnd = (event) => {
        if (!drag.current)
            return;
        const finalWidth = drag.current.width;
        drag.current = null;
        if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
            event.currentTarget.releasePointerCapture?.(event.pointerId);
        }
        setDragWidth(null);
        commitWidth(finalWidth);
    };
    const handleResizeKey = (event) => {
        let nextWidth;
        switch (event.key) {
            case "ArrowLeft":
                nextWidth = width - SIDEBAR_RESIZE_STEP;
                break;
            case "ArrowRight":
                nextWidth = width + SIDEBAR_RESIZE_STEP;
                break;
            case "Home":
                nextWidth = minimumWidth;
                break;
            case "End":
                nextWidth = maximumWidth;
                break;
            default:
                return;
        }
        event.preventDefault();
        commitWidth(nextWidth);
    };
    const handleTabKeyDown = (event, index) => {
        if (!tabs?.length)
            return;
        let nextIndex;
        switch (event.key) {
            case "ArrowLeft":
                nextIndex = (index - 1 + tabs.length) % tabs.length;
                break;
            case "ArrowRight":
                nextIndex = (index + 1) % tabs.length;
                break;
            case "Home":
                nextIndex = 0;
                break;
            case "End":
                nextIndex = tabs.length - 1;
                break;
            default:
                return;
        }
        event.preventDefault();
        setActiveTab(tabs[nextIndex].value);
        tabRefs.current[nextIndex]?.focus();
    };
    const Heading = headingLevel === 1 ? "h1" : headingLevel === 2 ? "h2" : "h3";
    const activeTabIndex = Math.max(0, tabs?.findIndex((item) => item.value === activeTab) ?? 0);
    const sidebarProps = {
        brand,
        navigation,
        secondaryNavigation,
        footer: sidebarFooter,
        activeItemId: activeItem,
        navigationLabel,
    };
    const toolbar = filters || toolbarActions ? (_jsxs("div", { className: "iu-dashboard-shell__toolbar", children: [filters ? _jsx("div", { className: "iu-dashboard-shell__filters", children: filters }) : null, toolbarActions ? _jsx("div", { className: "iu-dashboard-shell__toolbar-actions", children: toolbarActions }) : null] })) : null;
    const body = (_jsxs(_Fragment, { children: [toolbar, _jsx("div", { className: "iu-dashboard-shell__content", children: children })] }));
    return (_jsx(ShellLinkContext.Provider, { value: linkComponent, children: _jsxs("div", { ...props, ref: rootRef, "data-slot": "dashboard-shell", "data-resizing": dragWidth !== null ? "true" : undefined, className: cn("iu-dashboard-shell", className), style: rootStyle, children: [_jsxs("aside", { id: sidebarId, className: "iu-dashboard-shell__sidebar", children: [_jsx(SidebarContent, { ...sidebarProps, onSelect: setActiveItem }), _jsx("div", { role: "separator", "aria-orientation": "vertical", "aria-label": "Resize sidebar", "aria-controls": sidebarId, "aria-valuemin": minimumWidth, "aria-valuemax": maximumWidth, "aria-valuenow": width, tabIndex: 0, onPointerDown: handleResizeStart, onPointerMove: handleResizeMove, onPointerUp: handleResizeEnd, onPointerCancel: handleResizeEnd, onDoubleClick: () => commitWidth(defaultSidebarWidth), onKeyDown: handleResizeKey, className: "iu-dashboard-shell__resize-handle", children: _jsx("span", { "aria-hidden": "true", className: "iu-dashboard-shell__resize-line" }) })] }), _jsxs("section", { "aria-labelledby": titleId, inert: isDrawerOpen, className: "iu-dashboard-shell__main", children: [_jsxs("header", { className: "iu-dashboard-shell__header", children: [_jsxs("div", { className: "iu-dashboard-shell__header-row", children: [_jsxs("div", { className: "iu-dashboard-shell__heading-group", children: [_jsx(DashboardButton, { ref: menuButtonRef, variant: "secondary", size: "icon", className: "iu-dashboard-shell__menu-button", "aria-label": "Open navigation", "aria-expanded": isDrawerOpen, "aria-controls": drawerId, onClick: openDrawer, children: _jsx(Menu, { "aria-hidden": "true" }) }), _jsx(Heading, { id: titleId, className: "iu-dashboard-shell__title", children: title }), status ? (_jsxs("span", { className: "iu-dashboard-shell__status", "data-tone": statusTone, children: [_jsx("span", { "aria-hidden": "true", className: "iu-dashboard-shell__status-dot" }), status] })) : null] }), headerActions ? _jsx("div", { className: "iu-dashboard-shell__header-actions", children: headerActions }) : null] }), tabs?.length ? (_jsx("div", { role: "tablist", "aria-labelledby": titleId, className: "iu-dashboard-shell__tabs", children: tabs.map((item, index) => {
                                        const selected = item.value === activeTab;
                                        return (_jsx("button", { ref: (node) => {
                                                tabRefs.current[index] = node;
                                            }, type: "button", role: "tab", id: `${uid}-tab-${index}`, "aria-selected": selected, "aria-controls": tabPanelId, tabIndex: selected || (!activeTab && index === 0) ? 0 : -1, className: "iu-dashboard-shell__tab", "data-active": selected, onClick: () => setActiveTab(item.value), onKeyDown: (event) => handleTabKeyDown(event, index), children: item.label }, item.value));
                                    }) })) : null] }), tabs?.length ? (_jsx("div", { role: "tabpanel", id: tabPanelId, "aria-labelledby": `${uid}-tab-${activeTabIndex}`, className: "iu-dashboard-shell__body", children: body })) : (_jsx("div", { className: "iu-dashboard-shell__body", children: body }))] }), isDrawerOpen ? (_jsxs("div", { className: "iu-dashboard-shell__drawer-layer", children: [_jsx("div", { "aria-hidden": "true", className: "iu-dashboard-shell__drawer-backdrop", onClick: closeDrawer }), _jsx("div", { id: drawerId, role: "dialog", "aria-modal": "true", "aria-label": navigationLabel, className: "iu-dashboard-shell__drawer", onKeyDown: (event) => {
                                if (event.key === "Escape") {
                                    event.preventDefault();
                                    event.stopPropagation();
                                    closeDrawer();
                                }
                                else if (event.key === "Tab") {
                                    trapDrawerFocus(event);
                                }
                            }, children: _jsx(SidebarContent, { ...sidebarProps, onSelect: selectItemFromDrawer, onClose: closeDrawer, closeButtonRef: closeButtonRef }) })] })) : null] }) }));
}
//# sourceMappingURL=dashboard-shell.js.map