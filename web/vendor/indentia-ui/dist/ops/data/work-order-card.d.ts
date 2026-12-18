import { type OpsTone } from "./tones.js";
export type WorkOrderCardProps = {
    /** Work-order-nummer, bv. `"WO 9900024"` — gerenderd als chip. */
    id: string;
    /** Klant of hoofdregel, bv. `"Dell's Cafe"`. */
    title: string;
    /** Klant/asset-regel, bv. `"Atlanta, GA · Ice Machine"`. */
    subtitle?: string;
    description?: string;
    /** Statusbadge, bv. `{ label: "NEW", tone: "teal" }`. */
    status?: {
        label: string;
        tone?: OpsTone;
    };
    /** Prioriteit, bv. `"P3"`; tone via `priorityTone` (default per niveau). */
    priority?: string;
    priorityTone?: OpsTone;
    tags?: string[];
    /** Timer/SLA rechtsboven, bv. `"T-13"`. */
    timer?: string;
    timerTone?: OpsTone;
    selected?: boolean;
    onClick?: () => void;
    className?: string;
};
/**
 * C027 WorkOrderCard — losse taakkaart voor in feeds en dispatch-lijsten:
 * id-chip, klant/asset-regel, prioriteit, tags, timer en status.
 * Ref 010 (Hertz WO-44380), 041/042 (USG "All Work Orders").
 */
export declare function WorkOrderCard({ id, title, subtitle, description, status, priority, priorityTone, tags, timer, timerTone, selected, onClick, className, }: WorkOrderCardProps): import("react").JSX.Element;
//# sourceMappingURL=work-order-card.d.ts.map