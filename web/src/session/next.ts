/**
 * `?next=` handling for the login redirect. Only same-app absolute paths are
 * accepted, so a crafted link cannot send a user to another origin after
 * signing in (`//host`, `/\host`, `https://…` all fall back to `/`).
 */
export function safeNext(raw: string | null | undefined): string {
  if (!raw?.startsWith("/") || raw.startsWith("//") || raw.includes("\\") || [...raw].some((c) => c.charCodeAt(0) < 32))
    return "/";
  const url = new URL(raw, "https://arsenal.invalid");
  if (
    url.origin !== "https://arsenal.invalid" ||
    url.pathname.startsWith("//") ||
    /^\/(?:auth\/callback|callback|login|logout)(?:\/|$)/i.test(url.pathname)
  )
    return "/";
  return raw;
}

/** `/login?next=<path>` for the current location (`/` needs no `next`). */
export function loginPath(current: string): string {
  const next = safeNext(current);
  return next === "/" ? "/login" : `/login?next=${encodeURIComponent(next)}`;
}
