export type ServiceUnavailableOverlayProps = {
    /** When false, renders nothing. Defaults to true. */
    open?: boolean;
    title?: string;
    description?: string;
    retryLabel?: string;
    retryingLabel?: string;
    onRetry?: () => void;
    retrying?: boolean;
    className?: string;
};
/**
 * Blocking overlay for when IndentiaGraph / IndentiaDB is unreachable.
 *
 * Place inside a `position: relative` main/content shell — the overlay uses
 * `position: absolute; inset: 0` so the app header (outside that shell) stays
 * fully interactive (launcher, nav, user menu).
 *
 * Provenance: generalised from enterprise-search `GraphUnavailableModal`.
 */
export declare function ServiceUnavailableOverlay({ open, title, description, retryLabel, retryingLabel, onRetry, retrying, className, }: ServiceUnavailableOverlayProps): import("react").JSX.Element | null;
//# sourceMappingURL=service-unavailable-overlay.d.ts.map