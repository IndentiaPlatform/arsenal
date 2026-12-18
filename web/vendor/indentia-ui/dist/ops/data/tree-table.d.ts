import type { ReactNode } from "react";
import { type OpsTone } from "./tones.js";
export type TreeTableColumn = {
    id: string;
    label: string;
    align?: "left" | "center" | "right";
    /** CSS-breedte (bv. `"6rem"`); de eerste kolom vult de rest. */
    width?: string;
};
export type TreeTableStatus = {
    label: string;
    tone?: OpsTone;
};
export type TreeTableNode = {
    id: string;
    /** Celinhoud, uitgelijnd op `columns` (cells[0] = boomkolom). */
    cells: ReactNode[];
    status?: TreeTableStatus;
    children?: TreeTableNode[];
};
export type TreeTableProps = {
    columns: TreeTableColumn[];
    nodes: TreeTableNode[];
    /** Checkbox-kolom; checken van een node checkt ook alle descendants. */
    checkedIds?: string[];
    onCheckedChange?: (ids: string[]) => void;
    defaultExpandedIds?: string[];
    /** Header voor de status-badge-kolom; weglaten = geen statuskolom. */
    statusHeader?: string;
    className?: string;
};
/**
 * C022 TreeTable — hiërarchische tabel met expanders, checkboxes,
 * indent-guides en status-badges. Ref 045/048/049 (Field Navigator:
 * State → County → Farm → Tract met acres/cropland-kolommen).
 */
export declare function TreeTable({ columns, nodes, checkedIds, onCheckedChange, defaultExpandedIds, statusHeader, className, }: TreeTableProps): import("react").JSX.Element;
//# sourceMappingURL=tree-table.d.ts.map