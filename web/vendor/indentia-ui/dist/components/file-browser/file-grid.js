/**
 * FileGrid — rasterweergave (tegels) van de Verkenner: grote iconen of
 * thumbnails met de naam eronder. Zelfde interactie als FileList (selectie,
 * openen, inline hernoemen, prefetch, `data-node-id` voor het contextmenu).
 */
"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { cn } from "../../lib/utils.js";
import { FileTypeIcon, RenameInput } from "./file-rows.js";
export function FileGrid({ controller: c, labels: t, nodes }) {
    return (_jsx("div", { role: "listbox", "aria-multiselectable": true, "aria-label": t.itemsCount.replace("{count}", String(nodes.length)), className: "grid grid-cols-[repeat(auto-fill,minmax(6.5rem,1fr))] gap-1 p-2", children: nodes.map((node) => {
            const selected = c.selectedIds.has(node.id);
            const renaming = c.renamingId === node.id;
            return (_jsxs("div", { "data-node-id": node.id, role: "option", "aria-selected": selected, className: cn("flex cursor-default select-none flex-col items-center gap-1.5 rounded-md border border-transparent px-2 py-3", selected
                    ? "border-border bg-accent text-accent-foreground"
                    : "hover:bg-muted/60", c.isCut(node) && "opacity-50"), onClick: (e) => c.select(node, { meta: e.metaKey || e.ctrlKey, shift: e.shiftKey }), onDoubleClick: () => c.openNode(node), onPointerEnter: () => {
                    if (node.kind === "folder")
                        c.prefetch(node.path);
                }, children: [node.thumbnailUrl ? (_jsx("img", { src: node.thumbnailUrl, alt: "", loading: "lazy", className: "size-10 rounded-sm object-cover" })) : (_jsx(FileTypeIcon, { node: node, className: "size-9" })), renaming ? (_jsx(RenameInput, { defaultValue: node.name, onCommit: (name) => void c.commitRename(node.id, name), onCancel: () => c.cancelRename() })) : (_jsx("span", { className: "line-clamp-2 w-full break-all text-center text-xs leading-tight", children: node.name }))] }, node.id));
        }) }));
}
//# sourceMappingURL=file-grid.js.map