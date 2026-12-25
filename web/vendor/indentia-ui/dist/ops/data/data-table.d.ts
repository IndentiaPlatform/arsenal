import type { ReactNode } from "react";
import { type ColumnDef, type RowData } from "@tanstack/react-table";
import { type OpsTone } from "./tones.js";
/**
 * Heat-waarde voor per-cel achtergrondkleuring (Hertz +1Hr..+7Hr kolommen,
 * ref 011/017): `'pos'`/`'neg'`/`'neutral'` voor vaste intensiteit, of een
 * genormaliseerd getal in [-1, 1] — teken bepaalt groen (chart-2) vs rood
 * (destructive), |waarde| bepaalt de opacity-stap. Buiten ±1 wordt geclamped.
 */
export type HeatValue = "pos" | "neg" | "neutral" | number;
declare module "@tanstack/react-table" {
    interface ColumnMeta<TData extends RowData, TValue> {
        /** C021: per-cel heat-kleuring op basis van de celwaarde. */
        heat?: (value: TValue) => HeatValue | undefined;
        /** Celuitlijning (numerieke kolommen meestal `right`). */
        align?: "left" | "center" | "right";
    }
}
/** Vertaal een HeatValue naar een token-gebaseerde achtergrondklasse. */
export declare function heatClass(heat: HeatValue | undefined | null): string;
/** Kleine status-badge voor in cellen (LIVE, NEW, OPEN, …). */
export declare function CellBadge({ tone, className, children, }: {
    tone?: OpsTone;
    className?: string;
    children: ReactNode;
}): import("react").JSX.Element;
/** Identifier-chip voor in cellen (VIN's, WO-nummers, codes). */
export declare function CellChip({ icon, mono, className, children, }: {
    icon?: ReactNode;
    mono?: boolean;
    className?: string;
    children: ReactNode;
}): import("react").JSX.Element;
export type DataTableDensity = "compact" | "normal";
export type DataTableProps<TData, TValue> = {
    columns: ColumnDef<TData, TValue>[];
    data: TData[];
    /** Stabiele row-id; default de array-index. */
    getRowId?: (row: TData, index: number) => string;
    /** Controlled selectie; zonder deze prop is selectie intern (klik = select). */
    selectedRowId?: string;
    onRowClick?: (row: TData, rowId: string) => void;
    /**
     * Rij openen (detail/bewerken): dubbelklik of Enter. Klik/Spatie blijft
     * selecteren via `onRowClick`. Desktop-conventie: select ≠ open.
     */
    onRowOpen?: (row: TData, rowId: string) => void;
    /** Toon een filter-rij onder de header voor filterbare kolommen. */
    showColumnFilters?: boolean;
    density?: DataTableDensity;
    /** Max hoogte van de scroll-container; activeert de sticky header. */
    maxHeight?: number | string;
    /** @deprecated Gebruik `emptyLabel`. */
    emptyMessage?: string;
    /** Tekst bij lege resultaten. */
    emptyLabel?: string;
    className?: string;
};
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
export declare function DataTable<TData, TValue>({ columns, data, getRowId, selectedRowId, onRowClick, onRowOpen, showColumnFilters, density, maxHeight, emptyMessage, emptyLabel, className, }: DataTableProps<TData, TValue>): import("react").JSX.Element;
//# sourceMappingURL=data-table.d.ts.map