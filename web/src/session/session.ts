/**
 * Browser session bookkeeping. The tokens themselves live in httpOnly cookies
 * set by `/api/v1/auth/*`; the UI only tracks when the access token expires so
 * it can refresh shortly before, and tells the app when the session is gone.
 */
import { auth } from "../api/auth";
import { setUnauthorizedHandler } from "../api/http";

const EXPIRY_KEY = "arsenal.session.expiresAt";
/** Refresh this long before the access token expires. */
export const REFRESH_LEAD_MS = 60_000;
const MIN_DELAY_MS = 5_000;

type Listener = () => void;
const expiredListeners = new Set<Listener>();
const renewedListeners = new Set<Listener>();

export function expiresAt(): number | null {
  const v = Number(sessionStorage.getItem(EXPIRY_KEY));
  return Number.isFinite(v) && v > 0 ? v : null;
}

/** Record a login/refresh answer (`expires_in` is in seconds). */
export function recordTokens(expiresInSeconds: number | undefined, now = Date.now()) {
  if (expiresInSeconds && expiresInSeconds > 0) {
    sessionStorage.setItem(EXPIRY_KEY, String(now + expiresInSeconds * 1000));
  } else {
    sessionStorage.removeItem(EXPIRY_KEY);
  }
  renewedListeners.forEach((l) => l());
}

export function clearSession() {
  sessionStorage.removeItem(EXPIRY_KEY);
}

/** Milliseconds until the next silent refresh, or null when the expiry is unknown. */
export function refreshDelay(now = Date.now()): number | null {
  const at = expiresAt();
  if (at === null) return null;
  return Math.max(MIN_DELAY_MS, at - now - REFRESH_LEAD_MS);
}

let inflight: Promise<boolean> | null = null;

/** Renew the session from the refresh cookie; concurrent callers share one call. */
export function refreshSession(): Promise<boolean> {
  inflight ??= auth
    .refresh()
    .then((r) => {
      recordTokens(r?.expires_in);
      return true;
    })
    .catch(() => {
      clearSession();
      expiredListeners.forEach((l) => l());
      return false;
    })
    .finally(() => {
      inflight = null;
    });
  return inflight;
}

export function onSessionExpired(l: Listener): () => void {
  expiredListeners.add(l);
  return () => void expiredListeners.delete(l);
}

export function onSessionRenewed(l: Listener): () => void {
  renewedListeners.add(l);
  return () => void renewedListeners.delete(l);
}

// Any API call that answers 401 first tries one silent refresh.
setUnauthorizedHandler(refreshSession);
