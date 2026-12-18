/**
 * FileBrowser — de Indentia "Verkenner": een bron-agnostisch
 * bestandsbrowser-component met het Windows-Verkenner-interactiemodel
 * (back/forward, breadcrumb, favorieten, contextmenu, kopiëren/knippen/
 * plakken) in de Indentia-huisstijl. Data loopt uitsluitend via de
 * `FileSystemAdapter`- en `ViewResolver`-props; de component zelf doet geen
 * enkele service-call. Snelheid komt uit de ListingCache (stale-while-
 * revalidate) en prefetch-bij-hover — zie file-browser-store.ts.
 */
"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import * as React from "react";
import { FolderOpen, TriangleAlert } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Button } from "../../primitives/button.js";
import { ContextMenu, ContextMenuContent, ContextMenuTrigger, } from "../../primitives/context-menu.js";
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle, } from "../../primitives/empty.js";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup, } from "../../primitives/resizable.js";
import { Skeleton } from "../../primitives/skeleton.js";
import { AddressBar } from "./address-bar.js";
import { BrowserSidebar } from "./browser-sidebar.js";
import { BrowserBackgroundMenuItems, FileItemMenuItems, } from "./file-context-menu.js";
import { FileGrid } from "./file-grid.js";
import { FileList } from "./file-list.js";
import { StatusBar } from "./status-bar.js";
import { useFileBrowser, } from "./use-file-browser.js";
import { DEFAULT_FILE_BROWSER_LABELS, } from "./types.js";
export function FileBrowser({ labels, className, showSidebar = true, detailPanel, onSelectionChange, ...options }) {
    const t = { ...DEFAULT_FILE_BROWSER_LABELS, ...labels };
    const browser = useFileBrowser(options);
    const [menuFor, setMenuFor] = React.useState("background");
    /** Rechtermuisklik bepaalt het menu: op een rij = item-menu, anders achtergrond. */
    const handleContextMenu = (e) => {
        const rowEl = e.target.closest("[data-node-id]");
        if (rowEl?.dataset.nodeId) {
            const node = browser.listing.nodes.find((n) => n.id === rowEl.dataset.nodeId);
            if (node && !browser.selectedIds.has(node.id)) {
                browser.select(node, {});
            }
            setMenuFor("item");
        }
        else {
            setMenuFor("background");
        }
    };
    const handleKeyDown = (e) => {
        const target = e.target;
        if (target.closest("input, textarea, [contenteditable=true]"))
            return;
        const mod = e.metaKey || e.ctrlKey;
        const key = e.key.toLowerCase();
        if (mod && key === "a") {
            e.preventDefault();
            browser.selectAll();
        }
        else if (mod && key === "c") {
            e.preventDefault();
            browser.copySelection("copy");
        }
        else if (mod && key === "x") {
            e.preventDefault();
            browser.copySelection("cut");
        }
        else if (mod && key === "v") {
            e.preventDefault();
            void browser.paste();
        }
        else if (e.key === "Delete") {
            e.preventDefault();
            void browser.deleteSelection();
        }
        else if (e.key === "Backspace") {
            e.preventDefault();
            browser.goUp();
        }
        else if (e.key === "Enter") {
            e.preventDefault();
            browser.openSelected();
        }
        else if (e.key === "F2") {
            const last = [...browser.selectedIds].at(-1);
            if (last) {
                e.preventDefault();
                browser.startRename(last);
            }
        }
        else if (e.key === "Escape") {
            browser.clearSelection();
        }
        else if (e.key === "ArrowDown") {
            e.preventDefault();
            browser.moveSelection(1);
        }
        else if (e.key === "ArrowUp") {
            e.preventDefault();
            browser.moveSelection(-1);
        }
    };
    const { listing } = browser;
    const notifySelection = React.useRef(onSelectionChange);
    React.useEffect(() => { notifySelection.current = onSelectionChange; });
    React.useEffect(() => {
        notifySelection.current?.(listing.nodes.filter(node => browser.selectedIds.has(node.id)));
    }, [listing.nodes, browser.selectedIds]);
    const menuNodes = listing.nodes.filter((n) => browser.selectedIds.has(n.id));
    const content = () => {
        if (listing.status === "loading") {
            return (_jsx("div", { className: "flex flex-col gap-1 p-2", "aria-busy": "true", children: Array.from({ length: 8 }, (_, i) => (_jsx(Skeleton, { className: "h-6 w-full rounded-sm" }, i))) }));
        }
        if (listing.status === "error" && listing.nodes.length === 0) {
            return (_jsxs(Empty, { children: [_jsxs(EmptyHeader, { children: [_jsx(EmptyMedia, { variant: "icon", children: _jsx(TriangleAlert, { className: "text-destructive" }) }), _jsx(EmptyTitle, { className: "text-sm", children: t.errorTitle }), _jsx(EmptyDescription, { children: listing.error })] }), _jsx(Button, { variant: "outline", size: "sm", onClick: () => browser.refresh(), className: "mt-2", children: t.retry })] }));
        }
        if (listing.nodes.length === 0) {
            return (_jsx(Empty, { children: _jsxs(EmptyHeader, { children: [_jsx(EmptyMedia, { variant: "icon", children: _jsx(FolderOpen, {}) }), _jsx(EmptyTitle, { className: "text-sm", children: t.emptyTitle }), _jsx(EmptyDescription, { children: t.emptyDescription })] }) }));
        }
        return (_jsxs(_Fragment, { children: [browser.viewMode === "list" ? (_jsx(FileList, { controller: browser, labels: t, nodes: listing.nodes })) : (_jsx(FileGrid, { controller: browser, labels: t, nodes: listing.nodes })), listing.nextToken ? (_jsx("div", { className: "flex justify-center border-t border-border p-1.5", children: _jsx(Button, { variant: "ghost", size: "sm", className: "h-6 text-xs text-muted-foreground", onClick: () => void browser.loadMore(), children: t.loadMore }) })) : null] }));
    };
    return (_jsxs("div", { role: "region", "aria-label": "Bestandsbrowser", tabIndex: 0, onKeyDown: handleKeyDown, className: cn("flex h-full min-h-0 flex-col overflow-hidden rounded-md border border-border bg-background text-foreground outline-none focus-visible:ring-1 focus-visible:ring-ring", className), children: [_jsx(AddressBar, { controller: browser, labels: t, adapters: options.adapters, views: options.views }), _jsxs(ResizablePanelGroup, { className: "min-h-0 flex-1", children: [showSidebar ? (_jsxs(_Fragment, { children: [_jsx(ResizablePanel, { defaultSize: 20, minSize: 12, maxSize: 40, className: "min-w-36 border-r border-border", children: _jsx(BrowserSidebar, { controller: browser, labels: t, adapters: options.adapters, views: options.views }) }), _jsx(ResizableHandle, {})] })) : null, _jsx(ResizablePanel, { className: "min-w-0", children: _jsxs(ContextMenu, { children: [_jsx(ContextMenuTrigger, { asChild: true, children: _jsx("div", { className: "h-full min-h-0 overflow-y-auto", onContextMenu: handleContextMenu, onClick: (e) => {
                                            if (!e.target.closest("[data-node-id]")) {
                                                browser.clearSelection();
                                            }
                                        }, children: content() }) }), _jsx(ContextMenuContent, { className: "w-52", children: menuFor === "item" && menuNodes.length > 0 ? (_jsx(FileItemMenuItems, { controller: browser, labels: t, nodes: menuNodes })) : (_jsx(BrowserBackgroundMenuItems, { controller: browser, labels: t })) })] }) }), detailPanel ? (_jsxs(_Fragment, { children: [_jsx(ResizableHandle, {}), _jsx(ResizablePanel, { defaultSize: 30, minSize: 20, className: "min-w-48 border-l border-border", children: detailPanel })] })) : null] }), _jsx(StatusBar, { controller: browser, labels: t })] }));
}
//# sourceMappingURL=file-browser.js.map