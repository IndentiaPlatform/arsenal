/**
 * Contextmenu's van de FileBrowser: het item-menu (rechtermuisklik op één of
 * meer geselecteerde nodes) en het achtergrond-menu (leeg vlak). Items
 * verdwijnen op basis van adapter-capabilities — virtuele views zijn zo
 * automatisch read-only.
 */
"use client";
import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from "react/jsx-runtime";
import { CheckSquare, ClipboardPaste, Copy, Download, FolderOpen, FolderPlus, LayoutGrid, List, Pencil, RefreshCw, Scissors, Star, Trash2, } from "lucide-react";
import { ContextMenuItem, ContextMenuRadioGroup, ContextMenuRadioItem, ContextMenuSeparator, ContextMenuShortcut, ContextMenuSub, ContextMenuSubContent, ContextMenuSubTrigger, } from "../../primitives/context-menu.js";
/** Menu bij rechtermuisklik op geselecteerde bestanden/mappen. */
export function FileItemMenuItems({ controller: c, labels: t, nodes }) {
    if (nodes.length === 0)
        return null;
    const single = nodes.length === 1 ? nodes[0] : undefined;
    const adapter = c.currentAdapter;
    const caps = adapter?.capabilities;
    const downloadable = single?.kind === "file" && caps?.download && adapter?.downloadUrl;
    return (_jsxs(_Fragment, { children: [single ? (_jsxs(ContextMenuItem, { onSelect: () => c.openNode(single), children: [_jsx(FolderOpen, {}), t.open] })) : null, _jsx(ContextMenuSeparator, {}), caps?.move ? (_jsxs(ContextMenuItem, { onSelect: () => c.copySelection("cut"), children: [_jsx(Scissors, {}), t.cut, _jsx(ContextMenuShortcut, { children: "Ctrl+X" })] })) : null, caps?.copy ? (_jsxs(ContextMenuItem, { onSelect: () => c.copySelection("copy"), children: [_jsx(Copy, {}), t.copy, _jsx(ContextMenuShortcut, { children: "Ctrl+C" })] })) : null, c.canPaste ? (_jsxs(ContextMenuItem, { onSelect: () => void c.paste(single?.kind === "folder" ? single.path : undefined), children: [_jsx(ClipboardPaste, {}), t.paste, _jsx(ContextMenuShortcut, { children: "Ctrl+V" })] })) : null, _jsx(ContextMenuSeparator, {}), single && caps?.rename ? (_jsxs(ContextMenuItem, { onSelect: () => c.startRename(single.id), children: [_jsx(Pencil, {}), t.rename, _jsx(ContextMenuShortcut, { children: "F2" })] })) : null, caps?.delete ? (_jsxs(ContextMenuItem, { variant: "destructive", onSelect: () => void c.deleteSelection(), children: [_jsx(Trash2, {}), t.delete, _jsx(ContextMenuShortcut, { children: "Del" })] })) : null, _jsx(ContextMenuSeparator, {}), downloadable ? (_jsxs(ContextMenuItem, { onSelect: () => {
                    const url = adapter.downloadUrl?.(single);
                    if (url && typeof window !== "undefined") {
                        window.open(url, "_blank", "noopener,noreferrer");
                    }
                }, children: [_jsx(Download, {}), t.download] })) : null, single?.kind === "folder" && adapter ? (_jsxs(ContextMenuItem, { onSelect: () => c.addFavoriteNode(single), children: [_jsx(Star, {}), t.addFavorite] })) : null] }));
}
/** Menu bij rechtermuisklik op het lege vlak van het bestandsoverzicht. */
export function BrowserBackgroundMenuItems({ controller: c, labels: t }) {
    const caps = c.currentAdapter?.capabilities;
    return (_jsxs(_Fragment, { children: [c.canPaste ? (_jsxs(ContextMenuItem, { onSelect: () => void c.paste(), children: [_jsx(ClipboardPaste, {}), t.paste, _jsx(ContextMenuShortcut, { children: "Ctrl+V" })] })) : null, caps?.mkdir ? (_jsxs(ContextMenuItem, { onSelect: () => void c.createFolder(t.newFolderName), children: [_jsx(FolderPlus, {}), t.newFolder] })) : null, _jsxs(ContextMenuItem, { onSelect: () => c.selectAll(), children: [_jsx(CheckSquare, {}), t.selectAll, _jsx(ContextMenuShortcut, { children: "Ctrl+A" })] }), _jsx(ContextMenuSeparator, {}), _jsxs(ContextMenuItem, { onSelect: () => c.refresh(), children: [_jsx(RefreshCw, {}), t.refresh] }), _jsx(ContextMenuSeparator, {}), _jsxs(ContextMenuSub, { children: [_jsxs(ContextMenuSubTrigger, { children: [_jsx(LayoutGrid, {}), t.viewSection] }), _jsx(ContextMenuSubContent, { children: _jsxs(ContextMenuRadioGroup, { value: c.viewMode, onValueChange: (value) => c.setViewMode(value === "grid" ? "grid" : "list"), children: [_jsxs(ContextMenuRadioItem, { value: "list", children: [_jsx(List, { className: "mr-2" }), t.listView] }), _jsxs(ContextMenuRadioItem, { value: "grid", children: [_jsx(LayoutGrid, { className: "mr-2" }), t.gridView] })] }) })] })] }));
}
//# sourceMappingURL=file-context-menu.js.map