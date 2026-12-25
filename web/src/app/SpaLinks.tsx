import { useEffect } from "react";
import { matchRoutes, useNavigate, type RouteObject } from "react-router";
import { BASENAME } from "./base";

/** App path for a same-origin href under the router base, or null. */
export function appPathFor(href: string, origin: string, routes: RouteObject[]): string | null {
  let url: URL;
  try {
    url = new URL(href, origin);
  } catch {
    return null;
  }
  if (url.origin !== origin) return null;
  let path = url.pathname;
  if (BASENAME !== "/") {
    if (path !== BASENAME && !path.startsWith(`${BASENAME}/`)) return null;
    path = path.slice(BASENAME.length) || "/";
  }
  const matched = matchRoutes(routes, path);
  // Only the catch-all matched: not one of our pages (e.g. a platform link).
  if (!matched || matched[matched.length - 1]?.route.path === "*") return null;
  return `${path}${url.search}${url.hash}`;
}

/**
 * The shell's header nav, breadcrumbs and user menu render plain `<a href>`s.
 * Route clicks on links to our own pages through the router instead of a full
 * page load. Modified clicks, other targets and downloads are left alone.
 */
export function SpaLinks({ routes }: { routes: RouteObject[] }) {
  const navigate = useNavigate();
  useEffect(() => {
    const onClick = (e: MouseEvent) => {
      if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
      const a = (e.target as Element | null)?.closest?.("a[href]");
      if (!(a instanceof HTMLAnchorElement)) return;
      if ((a.target && a.target !== "_self") || a.hasAttribute("download")) return;
      const to = appPathFor(a.getAttribute("href") ?? "", window.location.origin, routes);
      if (to === null) return;
      e.preventDefault();
      navigate(to);
    };
    document.addEventListener("click", onClick);
    return () => document.removeEventListener("click", onClick);
  }, [navigate, routes]);
  return null;
}
