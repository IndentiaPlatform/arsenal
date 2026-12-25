"use client";
import { useCallback, useEffect, useState } from "react";
const DEFAULT_POLL_MS = 30_000;
function defaultIsHealthy(body) {
    return body?.status === "UP";
}
/**
 * Polls a backend readiness endpoint and exposes `down` when the service (or
 * its database component) is unavailable. Optimistic default (`down: false`)
 * avoids flashing the overlay on a healthy first paint.
 */
export function useServiceHealth({ healthUrl, pollIntervalMs = DEFAULT_POLL_MS, enabled = true, fetchImpl, isHealthy = defaultIsHealthy, }) {
    const [down, setDown] = useState(false);
    const [checking, setChecking] = useState(false);
    const doFetch = fetchImpl ?? (typeof fetch === "function" ? fetch : undefined);
    const check = useCallback(async () => {
        if (!doFetch)
            return;
        setChecking(true);
        try {
            const res = await doFetch(healthUrl, {
                headers: { Accept: "application/json" },
                credentials: "include",
            });
            const body = await res.json().catch(() => null);
            setDown(!isHealthy(body, res));
        }
        catch {
            setDown(true);
        }
        finally {
            setChecking(false);
        }
    }, [doFetch, healthUrl, isHealthy]);
    useEffect(() => {
        if (!enabled || !doFetch)
            return;
        void check();
        const id = setInterval(() => void check(), pollIntervalMs);
        return () => clearInterval(id);
    }, [check, enabled, pollIntervalMs, doFetch]);
    return { down, checking, retry: check };
}
//# sourceMappingURL=use-service-health.js.map