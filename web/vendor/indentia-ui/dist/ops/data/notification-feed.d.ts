export type NotificationKind = "pending" | "accepted" | "auto_accepted" | "rejected" | "reverted";
export type NotificationFeedItem = {
    id: string;
    kind: NotificationKind;
    title: string;
    /** Status line, e.g. `"Awaiting decision"` / `"Accepted"`. */
    statusLabel: string;
    /** Fact-class chip, e.g. `"Right"`. */
    factClass?: string;
    /** Always-human (held-line) class — shows the high-risk chip. */
    highRisk?: boolean;
    /** Pending → Accept/Reject actions are offered. */
    actionable?: boolean;
    /** Contradicts an existing accepted fact — shown with a warning icon + accent. */
    conflict?: boolean;
    /** Pre-formatted relative time, e.g. `"2 min ago"`. */
    time?: string;
};
export type NotificationFeedProps = {
    items: NotificationFeedItem[];
    /** Open the item's detail (whole row in compact mode, the title otherwise). */
    onOpen?: (id: string) => void;
    onAccept?: (id: string) => void;
    onReject?: (id: string) => void;
    /** Popup mode: drop the inline action buttons, make the whole row open the detail. */
    compact?: boolean;
    /** Disable action buttons while a decision is in flight (applies to every row). */
    busy?: boolean;
    /**
     * Scope the in-flight state to a single row: only the item whose id equals
     * `busyId` gets its action buttons disabled. Takes precedence over `busy`
     * when set; falls back to `busy` when undefined. Prevents one decision from
     * greying out the whole feed.
     */
    busyId?: string;
    acceptLabel?: string;
    rejectLabel?: string;
    highRiskLabel?: string;
    conflictLabel?: string;
    emptyText?: string;
    className?: string;
};
/**
 * NotificationFeed — presentational personal-KG notification list. Renders both
 * the header popup (`compact`: whole row opens detail, no buttons) and the full
 * screen (title opens detail, inline Accept/Reject). App-agnostic: the consumer
 * supplies items, opens/decisions via callbacks, and all labels.
 */
export declare function NotificationFeed({ items, onOpen, onAccept, onReject, compact, busy, busyId, acceptLabel, rejectLabel, highRiskLabel, conflictLabel, emptyText, className, }: NotificationFeedProps): import("react").JSX.Element;
//# sourceMappingURL=notification-feed.d.ts.map