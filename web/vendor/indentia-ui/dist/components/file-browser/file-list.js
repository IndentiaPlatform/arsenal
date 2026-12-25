/**
 * FileList — detailsweergave van de Verkenner: sorteerbare kolommen
 * (Naam/Grootte/Gewijzigd), inline hernoemen, selectie, prefetch bij hover.
 * Rijen dragen `data-node-id` zodat de container het contextmenu kan richten.
 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { ArrowDown, ArrowUp } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { FileTypeIcon, RenameInput, formatBytes, formatModified, } from "./file-rows.js";
const GRID_COLS = "grid-cols-[minmax(0,1fr)_6rem_9.5rem]";
export function FileList({ controller: c, labels: t, nodes }) {
    const sortHeader = (key, label, className) => {
        const active = c.sort.key === key;
        return (_jsxs("button", { type: "button", onClick: () => c.toggleSort(key), className: cn("flex items-center gap-1 truncate text-left uppercase tracking-wide hover:text-foreground", active && "text-foreground", className), "aria-sort": active ? (c.sort.direction === "asc" ? "ascending" : "descending") : undefined, children: [_jsx("span", { className: "truncate", children: label }), active ? (c.sort.direction === "asc" ? (_jsx(ArrowUp, { className: "size-3 shrink-0", "aria-hidden": true })) : (_jsx(ArrowDown, { className: "size-3 shrink-0", "aria-hidden": true }))) : null] }));
    };
    return (_jsxs("div", { role: "listbox", "aria-multiselectable": true, "aria-label": t.itemsCount.replace("{count}", String(nodes.length)), children: [_jsxs("div", { className: cn("sticky top-0 z-10 grid items-center gap-2 border-b border-border bg-background px-2 py-1 text-[11px] font-medium text-muted-foreground", GRID_COLS), children: [sortHeader("name", t.columnName), sortHeader("size", t.columnSize, "justify-end text-right"), sortHeader("modifiedAt", t.columnModified)] }), _jsx("div", { className: "p-1", children: nodes.map((node) => {
                    const selected = c.selectedIds.has(node.id);
                    const renaming = c.renamingId === node.id;
                    return (_jsxs("div", { "data-node-id": node.id, role: "option", "aria-selected": selected, className: cn("grid cursor-default select-none items-center gap-2 rounded-sm px-2 py-1 text-xs", GRID_COLS, selected
                            ? "bg-accent text-accent-foreground"
                            : "hover:bg-muted/60", c.isCut(node) && "opacity-50"), onClick: (e) => c.select(node, { meta: e.metaKey || e.ctrlKey, shift: e.shiftKey }), onDoubleClick: () => c.openNode(node), onPointerEnter: () => {
                            if (node.kind === "folder")
                                c.prefetch(node.path);
                        }, children: [_jsxs("div", { className: "flex min-w-0 items-center gap-1.5", children: [_jsx(FileTypeIcon, { node: node, className: "size-3.5 shrink-0" }), renaming ? (_jsx(RenameInput, { defaultValue: node.name, onCommit: (name) => void c.commitRename(node.id, name), onCancel: () => c.cancelRename() })) : (_jsx("span", { className: "truncate", children: node.name }))] }), _jsx("span", { className: "text-right tabular-nums text-muted-foreground", children: node.kind === "file" ? formatBytes(node.size) : "" }), _jsx("span", { className: "truncate text-muted-foreground", children: formatModified(node.modifiedAt) })] }, node.id));
                }) })] }));
}
//# sourceMappingURL=file-list.js.map