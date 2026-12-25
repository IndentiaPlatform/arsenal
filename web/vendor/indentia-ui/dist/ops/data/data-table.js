"use client";
import { jsx as _jsx, jsxs as _jsxs } from "react/jsx-runtime";
import { useState } from "react";
import { flexRender, getCoreRowModel, getFilteredRowModel, getSortedRowModel, useReactTable, } from "@tanstack/react-table";
import { ArrowDown, ArrowUp, ChevronsUpDown } from "lucide-react";
import { cn } from "../../lib/utils.js";
import { Input } from "../../primitives/input.js";
import { TableBody, TableCell, TableHead, TableHeader, TableRow, } from "../../primitives/table.js";
import { toneSoftClass } from "./tones.js";
const POS_STEPS = ["bg-chart-2/10", "bg-chart-2/20", "bg-chart-2/30", "bg-chart-2/45"];
const NEG_STEPS = ["bg-destructive/10", "bg-destructive/20", "bg-destructive/30", "bg-destructive/45"];
/** Vertaal een HeatValue naar een token-gebaseerde achtergrondklasse. */
export function heatClass(heat) {
    if (heat == null)
        return "";
    if (heat === "pos")
        return POS_STEPS[2];
    if (heat === "neg")
        return NEG_STEPS[2];
    if (heat === "neutral")
        return "bg-muted/40";
    if (typeof heat !== "number" || heat === 0 || Number.isNaN(heat))
        return "";
    const steps = heat > 0 ? POS_STEPS : NEG_STEPS;
    const t = Math.min(Math.abs(heat), 1);
    return steps[t <= 0.25 ? 0 : t <= 0.5 ? 1 : t <= 0.75 ? 2 : 3];
}
/** Kleine status-badge voor in cellen (LIVE, NEW, OPEN, …). */
export function CellBadge({ tone = "slate", className, children, }) {
    return (_jsx("span", { className: cn("inline-flex items-center rounded px-1.5 py-px text-[10px] font-semibold uppercase tracking-wide", toneSoftClass[tone], className), children: children }));
}
/** Identifier-chip voor in cellen (VIN's, WO-nummers, codes). */
export function CellChip({ icon, mono = true, className, children, }) {
    return (_jsxs("span", { className: cn("inline-flex items-center gap-1 rounded bg-muted px-1.5 py-px text-[11px] text-muted-foreground [&>svg]:size-3", mono && "font-mono", className), children: [icon, children] }));
}
/**
 * C021 DataTable — generieke getypte tabel op @tanstack/react-table met
 * sorting, single-click rij-selectie, optionele kolomfilters, sticky header
 * en per-cel heat-kleuring via kolom-meta. Ref 008/011/023/024/039
 * (Hertz Location Availability, McCarthy RFI's, PartsIQ).
 *
 * NB: gebruikt een eigen scroll-container i.p.v. de `Table`-primitive-wrapper
 * zodat de sticky header binnen één scrollport werkt; thead/tbody/rij/cel
 * komen wél uit de primitives.
 */
export function DataTable({ columns, data, getRowId, selectedRowId, onRowClick, onRowOpen, showColumnFilters = false, density = "compact", maxHeight, emptyMessage, emptyLabel, className, }) {
    const [sorting, setSorting] = useState([]);
    const [columnFilters, setColumnFilters] = useState([]);
    const [internalSelected, setInternalSelected] = useState(undefined);
    // eslint-disable-next-line react-hooks/incompatible-library -- TanStack Table v8 returns non-memoizable helpers by design.
    const table = useReactTable({
        data,
        columns,
        state: { sorting, columnFilters },
        onSortingChange: setSorting,
        onColumnFiltersChange: setColumnFilters,
        getCoreRowModel: getCoreRowModel(),
        getSortedRowModel: getSortedRowModel(),
        getFilteredRowModel: getFilteredRowModel(),
        ...(getRowId ? { getRowId } : {}),
    });
    const selected = selectedRowId ?? internalSelected;
    const compact = density === "compact";
    const headCls = compact ? "h-7 px-2 text-[11px]" : "h-9 px-3 text-xs";
    const cellCls = compact ? "px-2 py-1 text-xs" : "px-3 py-2 text-sm";
    return (_jsx("div", { className: cn("overflow-auto rounded-md border border-border bg-card", className), style: maxHeight != null ? { maxHeight } : undefined, children: _jsxs("table", { className: "w-full caption-bottom text-sm", children: [_jsxs(TableHeader, { className: "sticky top-0 z-10 bg-card", children: [table.getHeaderGroups().map((headerGroup) => (_jsx(TableRow, { className: "hover:bg-transparent", children: headerGroup.headers.map((header) => {
                                const meta = header.column.columnDef.meta;
                                const canSort = header.column.getCanSort();
                                const dir = header.column.getIsSorted();
                                return (_jsx(TableHead, { "aria-sort": canSort
                                        ? dir === "asc"
                                            ? "ascending"
                                            : dir === "desc"
                                                ? "descending"
                                                : "none"
                                        : undefined, className: cn(headCls, "whitespace-nowrap font-semibold uppercase tracking-wide text-muted-foreground", meta?.align === "right" && "text-right", meta?.align === "center" && "text-center"), children: header.isPlaceholder ? null : canSort ? (_jsxs("button", { type: "button", onClick: header.column.getToggleSortingHandler(), className: cn("inline-flex items-center gap-1 hover:text-foreground", dir && "text-foreground"), "aria-label": `Sort ${header.column.id}`, children: [flexRender(header.column.columnDef.header, header.getContext()), dir === "asc" ? (_jsx(ArrowUp, { className: "size-3" })) : dir === "desc" ? (_jsx(ArrowDown, { className: "size-3" })) : (_jsx(ChevronsUpDown, { className: "size-3 opacity-50" }))] })) : (flexRender(header.column.columnDef.header, header.getContext())) }, header.id));
                            }) }, headerGroup.id))), showColumnFilters ? (_jsx(TableRow, { className: "hover:bg-transparent", children: table.getHeaderGroups()[table.getHeaderGroups().length - 1]?.headers.map((header) => (_jsx(TableHead, { className: cn(headCls, "py-1"), children: header.column.getCanFilter() ? (_jsx(Input, { value: header.column.getFilterValue() ?? "", onChange: (e) => header.column.setFilterValue(e.target.value), placeholder: "Filter\u2026", "aria-label": `Filter ${header.column.id}`, className: "h-6 px-1.5 text-[11px] font-normal normal-case tracking-normal" })) : null }, `${header.id}-filter`))) })) : null] }), _jsx(TableBody, { children: table.getRowModel().rows.length === 0 ? (_jsx(TableRow, { children: _jsx(TableCell, { colSpan: table.getAllLeafColumns().length, className: cn(cellCls, "h-16 text-center text-muted-foreground"), children: emptyLabel ?? emptyMessage ?? "Geen resultaten" }) })) : (table.getRowModel().rows.map((row) => {
                        const isSelected = selected === row.id;
                        return (_jsx(TableRow, { "data-state": isSelected ? "selected" : undefined, tabIndex: onRowClick || onRowOpen ? 0 : undefined, onClick: () => {
                                if (selectedRowId === undefined)
                                    setInternalSelected(row.id);
                                onRowClick?.(row.original, row.id);
                            }, onDoubleClick: onRowOpen ? () => onRowOpen(row.original, row.id) : undefined, 
                            // Toetsenbord-activatie van klikbare rijen (WCAG 2.1.1):
                            // Enter opent (of selecteert zonder onRowOpen), Spatie selecteert.
                            onKeyDown: onRowClick || onRowOpen
                                ? (e) => {
                                    if (e.key === "Enter" || e.key === " ") {
                                        e.preventDefault();
                                        if (selectedRowId === undefined)
                                            setInternalSelected(row.id);
                                        if (e.key === "Enter" && onRowOpen) {
                                            onRowOpen(row.original, row.id);
                                        }
                                        else {
                                            onRowClick?.(row.original, row.id);
                                        }
                                    }
                                }
                                : undefined, className: cn((onRowClick || onRowOpen) &&
                                "cursor-pointer focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring", isSelected && "bg-primary/10"), children: row.getVisibleCells().map((cell) => {
                                const meta = cell.column.columnDef.meta;
                                const heat = meta?.heat?.(cell.getValue());
                                return (_jsx(TableCell, { className: cn(cellCls, "whitespace-nowrap", meta?.align === "right" && "text-right", meta?.align === "center" && "text-center", heatClass(heat)), children: flexRender(cell.column.columnDef.cell, cell.getContext()) }, cell.id));
                            }) }, row.id));
                    })) })] }) }));
}
//# sourceMappingURL=data-table.js.map