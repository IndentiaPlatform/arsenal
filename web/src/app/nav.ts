/**
 * Navigation model: two sections, Platform and Administration. The rail
 * switches between them; the sidebar lists the active section's pages.
 * Administration is only offered to admins (and route-guarded, see AdminRoute).
 */
import type { MessageKey } from "../i18n/messages";
import { MODEL_HUB, servedAll, SYSTEM_CONFIG, type Call } from "../api/served";

export type NavSectionId = "platform" | "admin";
/** `requires`: backend calls the page cannot work without; the item is hidden when one is unserved (api/served.ts). */
export type NavItem = { id: string; to: string; key: MessageKey; end?: boolean; requires?: Call[] };
export type NavSection = { id: NavSectionId; key: MessageKey; adminOnly: boolean; items: NavItem[] };

export const NAV_SECTIONS: NavSection[] = [
  {
    id: "platform",
    key: "nav.platform",
    adminOnly: false,
    items: [
      { id: "overview", to: "/", key: "nav.overview", end: true },
      { id: "artifacts", to: "/artifacts", key: "nav.artifacts" },
      { id: "packages", to: "/packages", key: "nav.packages" },
      { id: "builds", to: "/builds", key: "nav.builds" },
      { id: "hub-models", to: "/models", key: "nav.hubModels", requires: ["GET /api/hub/repos"] },
      { id: "datasets", to: "/datasets", key: "nav.datasets", requires: ["GET /api/hub/repos"] },
      { id: "discover", to: "/discover", key: "nav.discover", requires: ["GET /api/hub/upstreams"] },
      { id: "collections", to: "/collections", key: "nav.collections", requires: ["GET /api/collections"] },
      { id: "import", to: "/import", key: "nav.import", requires: ["GET /api/hub/imports"] },
      { id: "ollama", to: "/ollama", key: "nav.ollama", requires: ["GET /api/v1/me/ollama-keys"] },
      { id: "release-lifecycle", to: "/release-bundles", key: "nav.releaseLifecycle" },
      { id: "search", to: "/search", key: "nav.search" },
    ],
  },
  {
    id: "admin",
    key: "nav.admin",
    adminOnly: true,
    items: [
      { id: "admin-repositories", to: "/admin/repositories", key: "nav.admin.repositories" },
      { id: "governance", to: "/governance", key: "nav.governance" },
      { id: "models", to: "/admin/models", key: "nav.models", requires: MODEL_HUB },
      { id: "admin-access-requests", to: "/admin/access-requests", key: "nav.admin.accessRequests", requires: ["GET /api/hub/access-requests"] },
      { id: "distribution", to: "/distribution", key: "nav.distribution" },
      { id: "runtime", to: "/runtime", key: "nav.runtime" },
      { id: "admin-replications", to: "/admin/replications", key: "nav.admin.replications" },
      { id: "assurance", to: "/admin/scanning", key: "nav.scanning" },
      { id: "providers", to: "/admin/oidc", key: "nav.oidc" },
      { id: "admin-users", to: "/admin/users", key: "nav.admin.users" },
      { id: "admin-groups", to: "/admin/groups", key: "nav.admin.groups" },
      { id: "admin-permissions", to: "/admin/permissions", key: "nav.admin.permissions" },
      { id: "admin-roles", to: "/admin/roles", key: "nav.admin.roles" },
      { id: "admin-tokens", to: "/admin/tokens", key: "nav.admin.tokens" },
      { id: "admin-projects", to: "/admin/projects", key: "nav.admin.projects" },
      { id: "admin-environments", to: "/admin/environments", key: "nav.admin.environments" },
      { id: "admin-lifecycle", to: "/admin/lifecycle", key: "nav.admin.lifecycle" },
      { id: "admin-import-export", to: "/admin/import-export", key: "nav.admin.importExport" },
      {
        id: "admin-system-transfer",
        to: "/admin/import-export/system",
        key: "nav.admin.systemTransfer",
        requires: ["POST /artifactory/api/export/system", "POST /artifactory/api/import/system"],
      },
      { id: "admin-webhooks", to: "/admin/webhooks", key: "nav.admin.webhooks" },
      { id: "admin-settings", to: "/admin/settings", key: "nav.admin.settings" },
      { id: "admin-maintenance", to: "/admin/maintenance", key: "nav.admin.maintenance" },
      {
        id: "admin-backups",
        to: "/admin/backups",
        key: "nav.admin.backups",
        requires: [...SYSTEM_CONFIG, "POST /artifactory/api/export/system"],
      },
      { id: "admin-cleanup", to: "/admin/cleanup", key: "nav.admin.cleanup" },
      { id: "admin-monitoring", to: "/admin/monitoring", key: "nav.admin.monitoring" },
      { id: "admin-dashboard", to: "/admin/monitoring/dashboard", key: "nav.admin.dashboard", requires: ["GET /api/v1/admin/metrics/summary"] },
      {
        id: "admin-transfers",
        to: "/admin/monitoring/transfers",
        key: "nav.admin.transfers",
        requires: ["GET /api/v1/peers/transfers", "GET /api/v1/peers/transfers/tasks"],
      },
      { id: "admin-services", to: "/admin/monitoring/services", key: "nav.admin.services" },
      { id: "admin-storage", to: "/admin/monitoring/storage", key: "nav.admin.storage" },
      {
        id: "admin-logs",
        to: "/admin/monitoring/logs",
        key: "nav.admin.logs",
        requires: ["GET /artifactory/api/system/logs/config", "GET /artifactory/api/system/logs/data"],
      },
      {
        id: "admin-support",
        to: "/admin/monitoring/support",
        key: "nav.admin.support",
        requires: ["POST /artifactory/api/system/support/bundle", "GET /artifactory/api/system/support/bundle/:p/archive"],
      },
    ],
  },
];

/** Sections the user may see, without the items this server cannot serve. */
export function visibleSections(isAdmin: boolean): NavSection[] {
  return NAV_SECTIONS.filter((s) => isAdmin || !s.adminOnly).map((s) => ({
    ...s,
    items: s.items.filter((i) => servedAll(...(i.requires ?? []))),
  }));
}

export function sectionForPath(pathname: string): NavSectionId {
  return NAV_SECTIONS[1].items.some((item) => matches(item, pathname)) || pathname === "/admin" || pathname.startsWith("/admin/") ? "admin" : "platform";
}

function matches(item: NavItem, pathname: string): boolean {
  if (item.end || item.to === "/") return pathname === item.to;
  return pathname === item.to || pathname.startsWith(`${item.to}/`);
}

/** The nav item for a path (longest match), if any. */
export function activeItem(pathname: string): NavItem | undefined {
  return NAV_SECTIONS.flatMap((s) => s.items)
    .filter((i) => matches(i, pathname))
    .sort((a, b) => b.to.length - a.to.length)[0];
}
