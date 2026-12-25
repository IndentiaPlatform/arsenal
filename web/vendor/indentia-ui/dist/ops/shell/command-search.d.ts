import * as React from "react";
export type CommandSearchChip = {
    id: string;
    label: string;
};
export type CommandSearchItem = {
    id: string;
    label: string;
    icon?: React.ReactNode;
    /** Hint rechts in het resultaat, bv. een shortcut of objecttype. */
    hint?: string;
};
export type CommandSearchGroup = {
    id?: string;
    heading: string;
    items: CommandSearchItem[];
};
export type CommandSearchProps = {
    /** Bv. "Sam" — gebruikt voor de avatar-cirkel en de default placeholder. */
    assistantName?: string;
    placeholder?: string;
    /** Verwijderbare filter-chips in de zoekbalk. */
    chips?: CommandSearchChip[];
    onChipRemove?: (id: string) => void;
    groups: CommandSearchGroup[];
    onSelect?: (item: CommandSearchItem) => void;
    className?: string;
};
export declare function CommandSearch({ assistantName, placeholder, chips, onChipRemove, groups, onSelect, className, }: CommandSearchProps): React.JSX.Element;
//# sourceMappingURL=command-search.d.ts.map