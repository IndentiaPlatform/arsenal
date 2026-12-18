import { type OpsTone } from "./tones.js";
export type KanbanCard = {
    id: string;
    /** Hoofdregel, bv. `"Yamamoto Soy Farms"`. */
    title: string;
    /** Subregel, bv. `"EST $17.5K · NC"`. */
    subtitle?: string;
    /** 0–100; dunne voortgangsbalk onderin de kaart (ref 050/051). */
    progress?: number;
    tags?: string[];
    tone?: OpsTone;
};
export type KanbanColumn = {
    id: string;
    /** Stagetitel, bv. `"NOT STARTED"`. */
    title: string;
    /** Teller in de kolomkop, bv. `"57K"` of 12. */
    count?: string | number;
    /** Stage-omschrijving, bv. `"Application opened, awaiting crop data"`. */
    description?: string;
    /** Actor-label, bv. `"Producer"` of `"State Office"`. */
    actor?: string;
    cards: KanbanCard[];
};
export type KanbanBoardProps = {
    columns: KanbanColumn[];
    selectedCardId?: string;
    onCardSelect?: (id: string) => void;
    className?: string;
};
/**
 * C014 KanbanPipelineBoard — horizontale workflow-stages met genummerde
 * kolomkoppen, tellers, actor-labels en compacte cards met progress.
 * Ref 050/051 (FBA Fleet Flow: 7 stages, producer-cards met EST $ en %).
 */
export declare function KanbanBoard({ columns, selectedCardId, onCardSelect, className, }: KanbanBoardProps): import("react").JSX.Element;
//# sourceMappingURL=kanban-board.d.ts.map