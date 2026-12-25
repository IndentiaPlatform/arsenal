export type ActivityStatus = "running" | "queued" | "done" | "error";
export type ActivityItem = {
    id: string;
    /** Hoofdregel, bv. `"Farm 1284 · Tract 5512"`. */
    label: string;
    /** Statusregel, bv. `"Parsing program year"`. */
    sublabel?: string;
    status: ActivityStatus;
    /** Tijd rechts, bv. `"12:36 AM"`. */
    time?: string;
    /** 0–100; toont een dunne voortgangsbalk. */
    progress?: number;
};
export type ActivityFeedProps = {
    items: ActivityItem[];
    selectedId?: string;
    onSelect?: (id: string) => void;
    title?: string;
    className?: string;
};
/**
 * C026 ActivityFeed — compacte live activiteit/job-queue met gekleurde
 * status-dots, tijden en optionele progress. Ref 052 (Landmark Vision
 * job-feed), 054 (USDA live activity).
 */
export declare function ActivityFeed({ items, selectedId, onSelect, title, className }: ActivityFeedProps): import("react").JSX.Element;
//# sourceMappingURL=activity-feed.d.ts.map