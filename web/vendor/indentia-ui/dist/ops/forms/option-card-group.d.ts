import * as React from "react";
import type { LucideIcon } from "lucide-react";
export type OptionCardControl = "radio" | "toggle";
export type OptionCardItem = {
    id: string;
    title: string;
    description?: string;
    icon?: LucideIcon;
    /** "radio" = exclusieve keuze (selectedId); "toggle" = onafhankelijke aan/uit-switch. */
    control: OptionCardControl;
    /** Toggle-stand voor control "toggle". */
    enabled?: boolean;
    disabled?: boolean;
};
export type OptionCardGroupProps = {
    options: OptionCardItem[];
    /** Geselecteerde radio-optie. */
    selectedId?: string;
    onSelect?: (id: string) => void;
    /** Toggle-wissel voor opties met control "toggle". */
    onToggle?: (id: string, enabled: boolean) => void;
    className?: string;
};
/**
 * C050-deel OptionCardGroup — verticale stapel optiekaarten in de stijl van de
 * Apollo roll-off-strategie (ref screenshot 035: "Apollo defaults to rolling
 * forward" geselecteerd met accent-achtergrond; "Allow Apollo to downgrade" en
 * "Freeze all version changes" als toggle-rijen).
 */
export declare function OptionCardGroup({ options, selectedId, onSelect, onToggle, className, }: OptionCardGroupProps): React.JSX.Element;
//# sourceMappingURL=option-card-group.d.ts.map