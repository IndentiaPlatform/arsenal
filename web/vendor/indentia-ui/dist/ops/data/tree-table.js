"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { Fragment, useState } from "react";
import { ChevronRight } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Checkbox } from "../../primitives/checkbox.js";
import { TableBody, TableCell, TableHead, TableHeader, TableRow, } from "../../primitives/table.js";
import { toneSoftClass } from "./tones.js";
function collectIds(node) {
    return [node.id, ...(node.children ?? []).flatMap(collectIds)];
}
/**
 * C022 TreeTable — hiërarchische tabel met expanders, checkboxes,
 * indent-guides en status-badges. Ref 045/048/049 (Field Navigator:
 * State → County → Farm → Tract met acres/cropland-kolommen).
 */
export function TreeTable({ columns, nodes, checkedIds, onCheckedChange, defaultExpandedIds, statusHeader, className, }) {
    const [expanded, setExpanded] = useState(() => new Set(defaultExpandedIds ?? []));
    const checked = new Set(checkedIds ?? []);
    const showCheckboxes = onCheckedChange !== undefined;
    const toggleExpanded = (id) => {
        setExpanded((prev) => {
            const next = new Set(prev);
            if (next.has(id))
                next.delete(id);
            else
                next.add(id);
            return next;
        });
    };
    const toggleChecked = (node) => {
        if (!onCheckedChange)
            return;
        const ids = collectIds(node);
        const next = new Set(checked);
        if (next.has(node.id))
            ids.forEach((id) => next.delete(id));
        else
            ids.forEach((id) => next.add(id));
        onCheckedChange([...next]);
    };
    const renderNode = (node, depth) => {
        const hasChildren = (node.children?.length ?? 0) > 0;
        const isOpen = expanded.has(node.id);
        const isChecked = checked.has(node.id);
        const indeterminate = !isChecked && hasChildren && collectIds(node).slice(1).some((id) => checked.has(id));
        return (_jsxs(Fragment, { children: [_jsxs(TableRow, { "data-state": isChecked ? "selected" : undefined, children: [_jsx(TableCell, { className: "px-2 py-1 text-xs", children: _jsxs("span", { className: "flex items-center", children: [Array.from({ length: depth }).map((_, i) => (_jsx("span", { "aria-hidden": true, className: "ml-2 mr-1 inline-block w-2 self-stretch border-l border-border/60" }, i))), hasChildren ? (_jsx("button", { type: "button", onClick: () => toggleExpanded(node.id), "aria-label": isOpen ? "Collapse" : "Expand", "aria-expanded": isOpen, className: "mr-1 rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground", children: _jsx(ChevronRight, { className: cn("size-3.5 transition-transform", isOpen && "rotate-90") }) })) : (_jsx("span", { className: "mr-1 inline-block size-4.5", "aria-hidden": true })), showCheckboxes ? (_jsx(Checkbox, { checked: indeterminate ? "indeterminate" : isChecked, onCheckedChange: () => toggleChecked(node), "aria-label": `Select ${node.id}`, className: "mr-2 size-3.5" })) : null, _jsx("span", { className: "truncate font-medium text-foreground", children: node.cells[0] })] }) }), columns.slice(1).map((col, i) => (_jsx(TableCell, { className: cn("whitespace-nowrap px-2 py-1 text-xs text-muted-foreground", col.align === "right" && "text-right", col.align === "center" && "text-center"), children: node.cells[i + 1] }, col.id))), statusHeader !== undefined ? (_jsx(TableCell, { className: "px-2 py-1 text-right", children: node.status ? (_jsx("span", { className: cn("inline-flex items-center rounded px-1.5 py-px text-[10px] font-semibold uppercase tracking-wide", toneSoftClass[node.status.tone ?? "slate"]), children: node.status.label })) : null })) : null] }), hasChildren && isOpen ? node.children.map((child) => renderNode(child, depth + 1)) : null] }, node.id));
    };
    return (_jsx("div", { className: cn("overflow-auto rounded-md border border-border bg-card", className), children: _jsxs("table", { className: "w-full caption-bottom text-sm", children: [_jsx(TableHeader, { children: _jsxs(TableRow, { className: "hover:bg-transparent", children: [columns.map((col) => (_jsx(TableHead, { style: col.width ? { width: col.width } : undefined, className: cn("h-7 whitespace-nowrap px-2 text-[11px] font-semibold uppercase tracking-wide text-muted-foreground", col.align === "right" && "text-right", col.align === "center" && "text-center"), children: col.label }, col.id))), statusHeader !== undefined ? (_jsx(TableHead, { className: "h-7 px-2 text-right text-[11px] font-semibold uppercase tracking-wide text-muted-foreground", children: statusHeader })) : null] }) }), _jsx(TableBody, { children: nodes.map((node) => renderNode(node, 0)) })] }) }));
}
//# sourceMappingURL=tree-table.js.map