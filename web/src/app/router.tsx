import { createBrowserRouter, Navigate, useLocation, type RouteObject } from "react-router";
import { BASENAME } from "./base";
import { AdminRoute } from "./AdminRoute";
import { AuthGate } from "./AuthGate";
import { NAV_SECTIONS } from "./nav";
import { Shell } from "./Shell";
import { SpaLinks } from "./SpaLinks";
import type { ReactNode } from "react";
import { SYSTEM_CONFIG, type Call } from "../api/served";
import { NotServed, Served } from "../components/State";
import { LoginPage } from "../pages/LoginPage";
import { AuthCallbackPage } from "../pages/AuthCallbackPage";
import { GovernancePage } from "../governance/GovernancePage";
import { ModelsPage } from "../models/ModelsPage";
import { DistributionPage } from "../distribution/DistributionPage";
import { RuntimeSecurityPage } from "../runtime/RuntimeSecurityPage";
import { LogoutPage } from "../pages/LogoutPage";
import { OverviewPage } from "../pages/OverviewPage";
import { PlannedPage } from "../pages/PlannedPage";
import { ArtifactsPage } from "../artifacts/ArtifactsPage";
import { SearchPage } from "../pages/SearchPage";
import { AqlPage } from "../search/AqlPage";
import { PackagesPage } from "../packages/PackagesPage";
import { PackagePage } from "../packages/PackagePage";
import { VersionPage } from "../packages/VersionPage";
import { TokensPage, TokensRoute } from "../tokens/TokensPage";
import { ProfilePage } from "../profile/ProfilePage";
import { RepositoriesAdminPage } from "../repositories/RepositoriesAdminPage";
import { RepositoryCreatePage, RepositoryEditPage } from "../repositories/RepositoryEditorPage";
import { QuickCreatePage } from "../repositories/QuickCreatePage";
import { ReplicationsAdminPage } from "../repositories/ReplicationsAdminPage";
import { FederationConnectionsPage } from "../monitoring/FederationConnectionsPage";
import { FederationDashboardPage } from "../monitoring/FederationDashboardPage";
import { ServiceStatusPage } from "../monitoring/ServiceStatusPage";
import { StorageMonitorPage } from "../monitoring/StorageMonitorPage";
import { SupportBundlesPage } from "../monitoring/SupportBundlesPage";
import { SystemLogsPage } from "../monitoring/SystemLogsPage";
import { NotFoundPage } from "../pages/NotFoundPage";
import { EnvironmentsPage } from "../environments/EnvironmentsPage";
import { LifecycleAdminPage } from "../lifecycle/LifecycleAdminPage";
import { WebhookEditorPage } from "../webhooks/WebhookEditorPage";
import { WebhooksPage } from "../webhooks/WebhooksPage";
import { BuildsPage } from "../builds/BuildsPage";
import { BuildRoute } from "../builds/BuildPage";
import { RunRoute } from "../builds/RunPage";
import { ReleaseBundlesPage } from "../releases/ReleaseBundlesPage";
import { BundleRoute } from "../releases/BundlePage";
import { CreateBundlePage } from "../releases/CreateBundlePage";
import { VersionRoute } from "../releases/VersionPage";
import { SettingsIndexPage } from "../settings/SettingsIndexPage";
import { LayoutsPage } from "../settings/LayoutsPage";
import { PropertySetEditorPage, PropertySetsPage } from "../settings/PropertySetsPage";
import { PackageSettingsPage } from "../settings/PackageSettingsPage";
import { GeneralSettingsPage } from "../settings/GeneralSettingsPage";
import { MailSettingsPage } from "../settings/MailSettingsPage";
import { ProxiesPage } from "../settings/ProxiesPage";
import { SecuritySettingsPage } from "../security/SecuritySettingsPage";
import { KeysPage } from "../security/KeysPage";
import { ImportExportPage } from "../importexport/ImportExportPage";
import { SystemTransferPage } from "../importexport/SystemTransferPage";
import { MaintenancePage } from "../maintenance/MaintenancePage";
import { BackupsPage } from "../maintenance/BackupsPage";
import { CleanupPage } from "../cleanup/CleanupPage";
import { PolicyEditorPage } from "../cleanup/PolicyEditorPage";
import { UsersPage } from "../users/UsersPage";
import { GroupsPage } from "../groups/GroupsPage";
import { RolesPage } from "../roles/RolesPage";
import { ProjectsPage } from "../projects/ProjectsPage";
import { ProjectPage } from "../projects/ProjectPage";
import { PermissionsPage } from "../permissions/PermissionsPage";
import { PermissionCreatePage, PermissionEditPage } from "../permissions/PermissionEditorPage";


/** `page`, or the "not available" notice on a server that does not route `calls`. */
function needs(calls: Call[], page: ReactNode): ReactNode {
  return (
    <Served calls={calls} fallback={<NotServed />}>
      {page}
    </Served>
  );
}

const BUILT = new Set(["/", "/artifacts", "/packages", "/search", "/builds", "/release-bundles", "/governance", "/distribution", "/admin/models", "/runtime"]);

/** Navigation targets whose page comes in a later PLAN.md task. */
const planned: RouteObject[] = NAV_SECTIONS.flatMap((s) =>
  s.items
    .filter((i) => !BUILT.has(i.to))
    .map((i) => ({
      path: `${i.to.slice(1)}/*`,
      element: s.adminOnly ? (
        <AdminRoute>
          <PlannedPage />
        </AdminRoute>
      ) : (
        <PlannedPage />
      ),
    })),
);

/** Old `/repositories[/<repo>/<path>]` links open the artifact browser. */
function ToArtifacts() {
  const { pathname, search } = useLocation();
  return <Navigate replace to={`${pathname.replace(/^\/repositories/, "/artifacts")}${search}`} />;
}

/** `/admin/import-export` opens repository import and export (system import/export has its own item), keeping the query. */
function ToRepositoryTransfer() {
  const { search } = useLocation();
  return <Navigate replace to={`/admin/import-export/repositories${search}`} />;
}

/** `/admin/monitoring` opens its only built page for now, keeping the query (project scope). */
function ToFederationStatus() {
  const { search } = useLocation();
  return <Navigate replace to={`/admin/monitoring/federation${search}`} />;
}

/** `/release-lifecycle[/...]` (the name of the section) opens the release bundle pages, keeping the query. */
function ToReleaseBundles() {
  const { pathname, search } = useLocation();
  return <Navigate replace to={`${pathname.replace(/^\/release-lifecycle/, "/release-bundles")}${search}`} />;
}

/** `/admin/identity` (the former Identity & Access item) opens the users list, keeping the query. */
function ToUsers() {
  const { search } = useLocation();
  return <Navigate replace to={`/admin/users${search}`} />;
}

function AppLayout() {
  return (
    <AuthGate>
      <SpaLinks routes={routes} />
      <Shell />
    </AuthGate>
  );
}

export const routes: RouteObject[] = [
  { path: "/login", element: <LoginPage /> },
  { path: "/auth/callback", element: <AuthCallbackPage /> },
  { path: "/logout", element: <LogoutPage /> },
  {
    element: <AppLayout />,
    children: [
      { index: true, element: <OverviewPage /> },
      { path: "artifacts/*", element: <ArtifactsPage /> },
      { path: "repositories/*", element: <ToArtifacts /> },
      { path: "packages", element: <PackagesPage /> },
      { path: "packages/:type/:name", element: <PackagePage /> },
      { path: "packages/:type/:name/:version", element: <VersionPage /> },
      { path: "tokens", element: <TokensRoute /> },
      // Own profile and identity tokens (task 5.5).
      { path: "profile", element: <ProfilePage /> },
      { path: "search", element: <SearchPage /> },
      // Builds list and a build's runs (task 7.1); one run (task 7.2).
      { path: "builds", element: <BuildsPage /> },
      { path: "builds/:name", element: <BuildRoute /> },
      { path: "builds/:name/:number", element: <RunRoute /> },
      // Release bundles and their versions (task 8.1); the wizard (8.2) and a version's page (8.3) come later.
      { path: "release-bundles", element: <ReleaseBundlesPage /> },
      { path: "release-bundles/new", element: <CreateBundlePage /> },
      { path: "release-bundles/:name", element: <BundleRoute /> },
      { path: "release-bundles/:name/:version", element: <VersionRoute /> },
      { path: "governance", element: <AdminRoute><GovernancePage /></AdminRoute> },
      { path: "admin/models", element: <AdminRoute><ModelsPage /></AdminRoute> },
      { path: "distribution", element: <AdminRoute><DistributionPage /></AdminRoute> },
      { path: "runtime", element: <AdminRoute><RuntimeSecurityPage /></AdminRoute> },
      { path: "release-lifecycle/*", element: <ToReleaseBundles /> },
      {
        path: "admin/repositories",
        element: (
          <AdminRoute>
            <RepositoriesAdminPage />
          </AdminRoute>
        ),
      },
      {
        path: "admin/repositories/new/quick",
        element: (
          <AdminRoute>
            <QuickCreatePage />
          </AdminRoute>
        ),
      },
      {
        path: "admin/repositories/new/:class",
        element: (
          <AdminRoute>
            <RepositoryCreatePage />
          </AdminRoute>
        ),
      },
      {
        path: "admin/repositories/:class/:key/edit",
        element: (
          <AdminRoute>
            <RepositoryEditPage />
          </AdminRoute>
        ),
      },
      {
        path: "admin/replications",
        element: (
          <AdminRoute>
            <ReplicationsAdminPage />
          </AdminRoute>
        ),
      },
      // Monitoring: federation status (task 3.6); the Monitoring item opens it, the other monitoring pages have their own items.
      { path: "admin/monitoring", element: <ToFederationStatus /> },
      {
        path: "admin/monitoring/federation",
        element: (
          <AdminRoute>
            <FederationDashboardPage />
          </AdminRoute>
        ),
      },
      // System logs and support bundles (task 9.6), service status and storage (task 9.7).
      ...(
        [
          ["admin/monitoring/services", <ServiceStatusPage />],
          ["admin/monitoring/storage", <StorageMonitorPage />],
          ["admin/monitoring/logs", needs(["GET /artifactory/api/system/logs/config", "GET /artifactory/api/system/logs/data"], <SystemLogsPage />)],
          ["admin/monitoring/support", needs(["POST /artifactory/api/system/support/bundle", "GET /artifactory/api/system/support/bundle/:p/archive"], <SupportBundlesPage />)],
        ] as const
      ).map(([path, page]) => ({ path, element: <AdminRoute>{page}</AdminRoute> })),
      {
        path: "admin/monitoring/federation/:key/connections",
        element: (
          <AdminRoute>
            <FederationConnectionsPage />
          </AdminRoute>
        ),
      },
      // Settings: layouts, property sets and package settings (task 3.8), security (task 5.7), general (task 9.1), proxies (task 9.3), certificates and keys (task 9.4), mail (task 9.5); task 9.x adds the others.
      ...(
        [
          ["admin/settings", <SettingsIndexPage />],
          ["admin/settings/layouts", needs(SYSTEM_CONFIG, <LayoutsPage />)],
          ["admin/settings/property-sets", needs(SYSTEM_CONFIG, <PropertySetsPage />)],
          ["admin/settings/property-sets/new", needs(SYSTEM_CONFIG, <PropertySetEditorPage />)],
          ["admin/settings/property-sets/:name", needs(SYSTEM_CONFIG, <PropertySetEditorPage />)],
          ["admin/settings/packages", needs(SYSTEM_CONFIG, <PackageSettingsPage />)],
          ["admin/settings/security", <SecuritySettingsPage />],
          ["admin/settings/general", needs([...SYSTEM_CONFIG, "PUT /artifactory/api/system/configuration/baseUrl"], <GeneralSettingsPage />)],
          ["admin/settings/proxies", needs(SYSTEM_CONFIG, <ProxiesPage />)],
          ["admin/settings/mail", needs(SYSTEM_CONFIG, <MailSettingsPage />)],
          ["admin/security/keys", <KeysPage />],
        ] as const
      ).map(([path, page]) => ({ path, element: <AdminRoute>{page}</AdminRoute> })),
      // Import and export: repositories (task 3.9).
      { path: "admin/import-export", element: <ToRepositoryTransfer /> },
      // Maintenance, backups and system import/export (task 9.8).
      ...(
        [
          ["admin/maintenance", <MaintenancePage />],
          ["admin/backups", needs([...SYSTEM_CONFIG, "POST /artifactory/api/export/system"], <BackupsPage />)],
          ["admin/import-export/system", needs(["POST /artifactory/api/export/system", "POST /artifactory/api/import/system"], <SystemTransferPage />)],
          // Cleanup policies (task 9.9).
          ["admin/cleanup", <CleanupPage />],
          ["admin/cleanup/new/:kind", <PolicyEditorPage />],
          ["admin/cleanup/:kind/:key", <PolicyEditorPage />],
        ] as const
      ).map(([path, page]) => ({ path, element: <AdminRoute>{page}</AdminRoute> })),
      {
        path: "admin/import-export/repositories",
        element: (
          <AdminRoute>
            <ImportExportPage />
          </AdminRoute>
        ),
      },
      // Users (task 5.1); old `/admin/identity` links open it.
      { path: "admin/identity", element: <ToUsers /> },
      {
        path: "admin/users",
        element: (
          <AdminRoute>
            <UsersPage />
          </AdminRoute>
        ),
      },
      // Groups (task 5.2).
      {
        path: "admin/groups",
        element: (
          <AdminRoute>
            <GroupsPage />
          </AdminRoute>
        ),
      },
      // Permissions (task 5.3).
      ...(
        [
          ["admin/permissions", <PermissionsPage />],
          ["admin/permissions/new", <PermissionCreatePage />],
          ["admin/permissions/:name", <PermissionEditPage />],
        ] as const
      ).map(([path, page]) => ({ path, element: <AdminRoute>{page}</AdminRoute> })),
      // Global roles (task 5.6).
      {
        path: "admin/roles",
        element: (
          <AdminRoute>
            <RolesPage />
          </AdminRoute>
        ),
      },
      // Projects list, dashboard and one project's overview and storage (task 6.1).
      ...(
        [
          ["admin/projects", <ProjectsPage />],
          ["admin/projects/:key", <ProjectPage />],
          // Members and roles of a project (task 6.2).
          ["admin/projects/:key/members", <ProjectPage section="members" />],
          ["admin/projects/:key/roles", <ProjectPage section="roles" />],
          // Unassigned repositories and repositories shared into a project (task 6.3).
          ["admin/projects/unassigned", <ProjectsPage section="unassigned" />],
          ["admin/projects/:key/shared", <ProjectPage section="shared" />],
          // Global and project environments (task 6.4).
          ["admin/environments", <EnvironmentsPage />],
          // Stages and lifecycle (task 8.6).
          ["admin/lifecycle", <LifecycleAdminPage />],
          // Webhooks and their troubleshooting log (task 9.2).
          ["admin/webhooks", <WebhooksPage />],
          ["admin/webhooks/new", <WebhookEditorPage />],
          ["admin/webhooks/:key", <WebhookEditorPage />],
        ] as const
      ).map(([path, page]) => ({ path, element: <AdminRoute>{page}</AdminRoute> })),
      // Access tokens (task 5.4); `/tokens` sends admins here.
      {
        path: "admin/tokens",
        element: (
          <AdminRoute>
            <TokensPage />
          </AdminRoute>
        ),
      },
      // AQL query (task 4.3).
      { path: "search/aql", element: <AqlPage /> },
      ...planned,
      { path: "*", element: <NotFoundPage /> },
    ],
  },
];

export const createRouter = () => createBrowserRouter(routes, { basename: BASENAME });
