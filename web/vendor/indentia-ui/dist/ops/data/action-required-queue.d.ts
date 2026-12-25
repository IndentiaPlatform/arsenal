export type ActionRequiredSeverity = "critical" | "warning" | "info";
export type ActionRequiredItem = {
    id: string;
    title: string;
    severity: ActionRequiredSeverity;
    /** Verantwoordelijke, bv. `"County Office"` of `"NH53761"`. */
    owner?: string;
    /** Deadline, bv. `"Due in 2h"`. */
    due?: string;
    description?: string;
};
export type ActionRequiredQueueProps = {
    items: ActionRequiredItem[];
    /** Drilldown per item (pijl-knop rechts). */
    onDrilldown?: (id: string) => void;
    /** Kopregel; default `"Action required"`. */
    title?: string;
    /** Sorteer critical → warning → info; default true. */
    sortBySeverity?: boolean;
    className?: string;
};
/**
 * C056 ActionRequiredQueue — escalatiewachtrij met "ACTION REQUIRED"-kop,
 * teller, severity-badges en per-item drilldown. Ref 016 (Hertz action
 * required modal), 055 (USDA Command Center action queue).
 */
export declare function ActionRequiredQueue({ items, onDrilldown, title, sortBySeverity, className, }: ActionRequiredQueueProps): import("react").JSX.Element;
//# sourceMappingURL=action-required-queue.d.ts.map