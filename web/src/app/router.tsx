import { createBrowserRouter, Navigate, useLocation, type RouteObject } from "react-router";
import { BASENAME } from "./base";
import { AdminRoute } from "./AdminRoute";
import { AuthGate } from "./AuthGate";
import { Shell } from "./Shell";
import { SpaLinks } from "./SpaLinks";
import { lazy, Suspense, type ReactNode } from "react";
import { MODEL_HUB, SYSTEM_CONFIG, type Call } from "../api/served";
import { Loading, NativeOnly, NotServed, Served } from "../components/State";
import { LoginPage } from "../pages/LoginPage";
import { AuthCallbackPage } from "../pages/AuthCallbackPage";
import { LogoutPage } from "../pages/LogoutPage";
import { OverviewPage } from "../pages/OverviewPage";
import { SearchPage } from "../pages/SearchPage";
import { NotFoundPage } from "../pages/NotFoundPage";

// Load feature modules when their routes are visited.
const DocsPage = lazy(() => import("../docs/DocsPage").then((m) => ({ default: m.DocsPage })));
const ProvidersPage = lazy(() => import("../identity/ProvidersPage").then((m) => ({ default: m.ProvidersPage })));
const ScanningPage = lazy(() => import("../scanning/ScanningPage").then((m) => ({ default: m.ScanningPage })));
const GovernancePage = lazy(() => import("../governance/GovernancePage").then((m) => ({ default: m.GovernancePage })));
const ModelsPage = lazy(() => import("../models/ModelsPage").then((m) => ({ default: m.ModelsPage })));
const HubModelsPage = lazy(() => import("../hub/HubModelsPage").then((m) => ({ default: m.HubModelsPage })));
const ModelDetailPage = lazy(() => import("../hub/ModelDetailPage").then((m) => ({ default: m.ModelDetailPage })));
const HubDatasetsPage = lazy(() => import("../hub/HubDatasetsPage").then((m) => ({ default: m.HubDatasetsPage })));
const DatasetDetailPage = lazy(() => import("../hub/DatasetDetailPage").then((m) => ({ default: m.DatasetDetailPage })));
const DiscoverPage = lazy(() => import("../hub/DiscoverPage").then((m) => ({ default: m.DiscoverPage })));
const CollectionsPage = lazy(() => import("../hub/CollectionsPage").then((m) => ({ default: m.CollectionsPage })));
const CollectionDetailPage = lazy(() => import("../hub/CollectionsPage").then((m) => ({ default: m.CollectionDetailPage })));
const OllamaPage = lazy(() => import("../hub/OllamaPage").then((m) => ({ default: m.OllamaPage })));
const ImportPage = lazy(() => import("../hub/ImportPage").then((m) => ({ default: m.ImportPage })));
const AccessRequestsPage = lazy(() => import("../hub/AccessRequestsPage").then((m) => ({ default: m.AccessRequestsPage })));
const DistributionPage = lazy(() =>
  import("../distribution/DistributionPage").then((m) => ({ default: m.DistributionPage })),
);
const RuntimeSecurityPage = lazy(() =>
  import("../runtime/RuntimeSecurityPage").then((m) => ({ default: m.RuntimeSecurityPage })),
);
const ArtifactsPage = lazy(() => import("../artifacts/ArtifactsPage").then((m) => ({ default: m.ArtifactsPage })));
const AqlPage = lazy(() => import("../search/AqlPage").then((m) => ({ default: m.AqlPage })));
const PackagesPage = lazy(() => import("../packages/PackagesPage").then((m) => ({ default: m.PackagesPage })));
const PackagePage = lazy(() => import("../packages/PackagePage").then((m) => ({ default: m.PackagePage })));
const VersionPage = lazy(() => import("../packages/VersionPage").then((m) => ({ default: m.VersionPage })));
const TokensPage = lazy(() => import("../tokens/TokensPage").then((m) => ({ default: m.TokensPage })));
const TokensRoute = lazy(() => import("../tokens/TokensPage").then((m) => ({ default: m.TokensRoute })));
const ProfilePage = lazy(() => import("../profile/ProfilePage").then((m) => ({ default: m.ProfilePage })));
const RepositoriesAdminPage = lazy(() =>
  import("../repositories/RepositoriesAdminPage").then((m) => ({ default: m.RepositoriesAdminPage })),
);
const RepositoryCreatePage = lazy(() =>
  import("../repositories/RepositoryEditorPage").then((m) => ({ default: m.RepositoryCreatePage })),
);
const RepositoryEditPage = lazy(() =>
  import("../repositories/RepositoryEditorPage").then((m) => ({ default: m.RepositoryEditPage })),
);
const QuickCreatePage = lazy(() =>
  import("../repositories/QuickCreatePage").then((m) => ({ default: m.QuickCreatePage })),
);
const ReplicationsAdminPage = lazy(() =>
  import("../repositories/ReplicationsAdminPage").then((m) => ({ default: m.ReplicationsAdminPage })),
);
const FederationConnectionsPage = lazy(() =>
  import("../monitoring/FederationConnectionsPage").then((m) => ({ default: m.FederationConnectionsPage })),
);
const FederationDashboardPage = lazy(() =>
  import("../monitoring/FederationDashboardPage").then((m) => ({ default: m.FederationDashboardPage })),
);
const ServiceStatusPage = lazy(() =>
  import("../monitoring/ServiceStatusPage").then((m) => ({ default: m.ServiceStatusPage })),
);
const TransfersPage = lazy(() => import("../monitoring/TransfersPage").then((m) => ({ default: m.TransfersPage })));
const MetricsDashboardPage = lazy(() =>
  import("../monitoring/MetricsDashboardPage").then((m) => ({ default: m.MetricsDashboardPage })),
);
const StorageMonitorPage = lazy(() =>
  import("../monitoring/StorageMonitorPage").then((m) => ({ default: m.StorageMonitorPage })),
);
const SupportBundlesPage = lazy(() =>
  import("../monitoring/SupportBundlesPage").then((m) => ({ default: m.SupportBundlesPage })),
);
const SystemLogsPage = lazy(() => import("../monitoring/SystemLogsPage").then((m) => ({ default: m.SystemLogsPage })));
const EnvironmentsPage = lazy(() =>
  import("../environments/EnvironmentsPage").then((m) => ({ default: m.EnvironmentsPage })),
);
const LifecycleAdminPage = lazy(() =>
  import("../lifecycle/LifecycleAdminPage").then((m) => ({ default: m.LifecycleAdminPage })),
);
const WebhookEditorPage = lazy(() =>
  import("../webhooks/WebhookEditorPage").then((m) => ({ default: m.WebhookEditorPage })),
);
const WebhooksPage = lazy(() => import("../webhooks/WebhooksPage").then((m) => ({ default: m.WebhooksPage })));
const BuildsPage = lazy(() => import("../builds/BuildsPage").then((m) => ({ default: m.BuildsPage })));
const BuildRoute = lazy(() => import("../builds/BuildPage").then((m) => ({ default: m.BuildRoute })));
const RunRoute = lazy(() => import("../builds/RunPage").then((m) => ({ default: m.RunRoute })));
const ReleaseBundlesPage = lazy(() =>
  import("../releases/ReleaseBundlesPage").then((m) => ({ default: m.ReleaseBundlesPage })),
);
const BundleRoute = lazy(() => import("../releases/BundlePage").then((m) => ({ default: m.BundleRoute })));
const CreateBundlePage = lazy(() =>
  import("../releases/CreateBundlePage").then((m) => ({ default: m.CreateBundlePage })),
);
const VersionRoute = lazy(() => import("../releases/VersionPage").then((m) => ({ default: m.VersionRoute })));
const SettingsIndexPage = lazy(() =>
  import("../settings/SettingsIndexPage").then((m) => ({ default: m.SettingsIndexPage })),
);
const LayoutsPage = lazy(() => import("../settings/LayoutsPage").then((m) => ({ default: m.LayoutsPage })));
const PropertySetEditorPage = lazy(() =>
  import("../settings/PropertySetsPage").then((m) => ({ default: m.PropertySetEditorPage })),
);
const PropertySetsPage = lazy(() =>
  import("../settings/PropertySetsPage").then((m) => ({ default: m.PropertySetsPage })),
);
const PackageSettingsPage = lazy(() =>
  import("../settings/PackageSettingsPage").then((m) => ({ default: m.PackageSettingsPage })),
);
const GeneralSettingsPage = lazy(() =>
  import("../settings/GeneralSettingsPage").then((m) => ({ default: m.GeneralSettingsPage })),
);
const MailSettingsPage = lazy(() =>
  import("../settings/MailSettingsPage").then((m) => ({ default: m.MailSettingsPage })),
);
const ProxiesPage = lazy(() => import("../settings/ProxiesPage").then((m) => ({ default: m.ProxiesPage })));
const SecuritySettingsPage = lazy(() =>
  import("../security/SecuritySettingsPage").then((m) => ({ default: m.SecuritySettingsPage })),
);
const KeysPage = lazy(() => import("../security/KeysPage").then((m) => ({ default: m.KeysPage })));
const ImportExportPage = lazy(() =>
  import("../importexport/ImportExportPage").then((m) => ({ default: m.ImportExportPage })),
);
const SystemTransferPage = lazy(() =>
  import("../importexport/SystemTransferPage").then((m) => ({ default: m.SystemTransferPage })),
);
const MaintenancePage = lazy(() =>
  import("../maintenance/MaintenancePage").then((m) => ({ default: m.MaintenancePage })),
);
const BackupsPage = lazy(() => import("../maintenance/BackupsPage").then((m) => ({ default: m.BackupsPage })));
const CleanupPage = lazy(() => import("../cleanup/CleanupPage").then((m) => ({ default: m.CleanupPage })));
const PolicyEditorPage = lazy(() =>
  import("../cleanup/PolicyEditorPage").then((m) => ({ default: m.PolicyEditorPage })),
);
const UsersPage = lazy(() => import("../users/UsersPage").then((m) => ({ default: m.UsersPage })));
const GroupsPage = lazy(() => import("../groups/GroupsPage").then((m) => ({ default: m.GroupsPage })));
const RolesPage = lazy(() => import("../roles/RolesPage").then((m) => ({ default: m.RolesPage })));
const ProjectsPage = lazy(() => import("../projects/ProjectsPage").then((m) => ({ default: m.ProjectsPage })));
const ProjectPage = lazy(() => import("../projects/ProjectPage").then((m) => ({ default: m.ProjectPage })));
const PermissionsPage = lazy(() =>
  import("../permissions/PermissionsPage").then((m) => ({ default: m.PermissionsPage })),
);
const PermissionCreatePage = lazy(() =>
  import("../permissions/PermissionEditorPage").then((m) => ({ default: m.PermissionCreatePage })),
);
const PermissionEditPage = lazy(() =>
  import("../permissions/PermissionEditorPage").then((m) => ({ default: m.PermissionEditPage })),
);

/** `page`, or the "not available" notice on a server that does not route `calls`. */
function needs(calls: Call[], page: ReactNode): ReactNode {
  return (
    <Served calls={calls} fallback={<NotServed />}>
      {page}
    </Served>
  );
}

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
  { path: "/callback", element: <AuthCallbackPage /> },
  { path: "/auth/callback", element: <AuthCallbackPage /> },
  { path: "/logout", element: <LogoutPage /> },
  // Documentation: public, outside the sign-in gate and the shell (works for every runtime).
  {
    path: "/docs/*",
    element: (
      <Suspense fallback={<Loading />}>
        <DocsPage />
      </Suspense>
    ),
  },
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
      { path: "models", element: <HubModelsPage /> },
      { path: "models/:ns/:name", element: <ModelDetailPage /> },
      { path: "datasets", element: <HubDatasetsPage /> },
      { path: "datasets/:ns/:name", element: <DatasetDetailPage /> },
      { path: "discover", element: <DiscoverPage /> },
      { path: "collections", element: <CollectionsPage /> },
      { path: "collections/:owner/:slug", element: <CollectionDetailPage /> },
      { path: "ollama", element: <OllamaPage /> },
      { path: "import", element: <ImportPage /> },
      // Builds list and a build's runs (task 7.1); one run (task 7.2).
      { path: "builds", element: <BuildsPage /> },
      { path: "builds/:name", element: <BuildRoute /> },
      { path: "builds/:name/:number", element: <RunRoute /> },
      // Release bundles and their versions (task 8.1); creation wizard and version details.
      { path: "release-bundles", element: <ReleaseBundlesPage /> },
      { path: "release-bundles/new", element: <CreateBundlePage /> },
      { path: "release-bundles/:name", element: <BundleRoute /> },
      { path: "release-bundles/:name/:version", element: <VersionRoute /> },
      {
        path: "governance",
        element: (
          <AdminRoute>
            <GovernancePage />
          </AdminRoute>
        ),
      },
      {
        path: "admin/access-requests",
        element: (
          <AdminRoute>
            <AccessRequestsPage />
          </AdminRoute>
        ),
      },
      {
        path: "admin/models",
        element: (
          <AdminRoute>
            <Served calls={MODEL_HUB} fallback={<NativeOnly />}>
              <ModelsPage />
            </Served>
          </AdminRoute>
        ),
      },
      {
        path: "distribution",
        element: (
          <AdminRoute>
            <DistributionPage />
          </AdminRoute>
        ),
      },
      {
        path: "runtime",
        element: (
          <AdminRoute>
            <RuntimeSecurityPage />
          </AdminRoute>
        ),
      },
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
          ["admin/monitoring/dashboard", needs(["GET /api/v1/admin/metrics/summary"], <MetricsDashboardPage />)],
          ["admin/monitoring/transfers", needs(["GET /api/v1/peers/transfers", "GET /api/v1/peers/transfers/tasks"], <TransfersPage />)],
          ["admin/monitoring/services", <ServiceStatusPage />],
          ["admin/monitoring/storage", <StorageMonitorPage />],
          [
            "admin/monitoring/logs",
            needs(
              ["GET /artifactory/api/system/logs/config", "GET /artifactory/api/system/logs/data"],
              <SystemLogsPage />,
            ),
          ],
          [
            "admin/monitoring/support",
            needs(
              ["POST /artifactory/api/system/support/bundle", "GET /artifactory/api/system/support/bundle/:p/archive"],
              <SupportBundlesPage />,
            ),
          ],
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
          [
            "admin/settings/general",
            needs([...SYSTEM_CONFIG, "PUT /artifactory/api/system/configuration/baseUrl"], <GeneralSettingsPage />),
          ],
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
          [
            "admin/import-export/system",
            needs(
              ["POST /artifactory/api/export/system", "POST /artifactory/api/import/system"],
              <SystemTransferPage />,
            ),
          ],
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
      {
        path: "admin/oidc",
        element: (
          <AdminRoute>
            <ProvidersPage />
          </AdminRoute>
        ),
      },
      {
        path: "admin/scanning/*",
        element: (
          <AdminRoute>
            <ScanningPage />
          </AdminRoute>
        ),
      },
      { path: "*", element: <NotFoundPage /> },
    ],
  },
];

export const createRouter = () => createBrowserRouter(routes, { basename: BASENAME });
