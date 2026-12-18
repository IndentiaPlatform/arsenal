export type UseServiceHealthOptions = {
    /** Readiness or health probe URL (same-origin, credentials included). */
    healthUrl: string;
    pollIntervalMs?: number;
    enabled?: boolean;
    fetchImpl?: typeof fetch;
    /** Default: JSON body has `status === "UP"`. */
    isHealthy?: (body: unknown, response: Response) => boolean;
};
/**
 * Polls a backend readiness endpoint and exposes `down` when the service (or
 * its database component) is unavailable. Optimistic default (`down: false`)
 * avoids flashing the overlay on a healthy first paint.
 */
export declare function useServiceHealth({ healthUrl, pollIntervalMs, enabled, fetchImpl, isHealthy, }: UseServiceHealthOptions): {
    down: boolean;
    checking: boolean;
    retry: () => Promise<void>;
};
//# sourceMappingURL=use-service-health.d.ts.map