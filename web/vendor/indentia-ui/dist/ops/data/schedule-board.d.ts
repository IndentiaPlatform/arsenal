import { type OpsTone } from "./tones.js";
export type ScheduleResource = {
    id: string;
    /** Resourcenaam (technicus, baai, voertuiggroep). */
    label: string;
    sublabel?: string;
};
export type ScheduleAssignment = {
    id: string;
    resourceId: string;
    /** Startuur (fractioneel toegestaan, bv. 9.5 = 09:30). */
    start: number;
    /** Einduur (fractioneel toegestaan). */
    end: number;
    label: string;
    sublabel?: string;
    tone?: OpsTone;
};
export type ScheduleBoardProps = {
    resources: ScheduleResource[];
    assignments: ScheduleAssignment[];
    /** Eerste uur op de as; default 8. */
    startHour?: number;
    /** Laatste uur (exclusief); default 18. */
    endHour?: number;
    formatHour?: (hour: number) => string;
    selectedId?: string;
    onSlotClick?: (assignment: ScheduleAssignment) => void;
    className?: string;
};
/**
 * C028 ScheduleBoard — timeline/Gantt-lite met resources als rijen, een
 * uren-as en assignment-blokken op een puur CSS-grid (geen dnd-dependency).
 * Ref 041/042 (USG dispatch board: technician-rijen met work-order-blokken).
 */
export declare function ScheduleBoard({ resources, assignments, startHour, endHour, formatHour, selectedId, onSlotClick, className, }: ScheduleBoardProps): import("react").JSX.Element;
//# sourceMappingURL=schedule-board.d.ts.map