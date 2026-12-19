import { http, HttpResponse } from "msw";
import type { Provider, ProviderInput } from "../api/identity";
import type { LoginPageSettings } from "../api/types";
import type { Bill, Policy, Watch, ExceptionRule, Scan, Finding, Report } from "../api/scanning";

const oidc = "*/api/v1/admin/sso/oidc";
const scans = "*/api/v1/security";
const sbom = "*/api/v1/sbom";
const policies = "*/xray/api/v2/policies";
const watches = "*/xray/api/v2/watches";
const ignore = "*/xray/api/v1/ignore_rules";
const staging = "*/api/v1/curation/packages";
const empty = () => new HttpResponse(null, { status: 204 });
const missing = () => HttpResponse.json({ message: "Not found" }, { status: 404 });
const artifact = "10000000-0000-4000-8000-000000000001";
const repository = "20000000-0000-4000-8000-000000000002";
const initial = () => ({
  loginPage: { mode: "form", sso_provider: null } as LoginPageSettings,
  reports: new Map<number, Report>(),
  providers: new Map<string, Provider>(),
  policies: new Map<string, Policy & { project_key?: string }>(),
  watches: new Map<string, Watch & { project_key?: string }>(),
  exceptions: new Map<string, ExceptionRule & { id: string }>(),
  scans: [
    {
      id: "s1",
      artifact_id: artifact,
      artifact_name: "example-1.0.jar",
      repository_id: repository,
      scan_type: "trivy",
      status: "completed",
      findings_count: 1,
      high_count: 1,
      critical_count: 0,
    },
  ] as Scan[],
  findings: [
    {
      id: "f1",
      severity: "high",
      title: "Sample finding",
      affected_component: "example",
      affected_version: "1.0",
      fixed_version: "1.1",
      is_acknowledged: false,
    },
  ] as Finding[],
  bills: [] as Bill[],
  staged: [{ id: "p1", package_name: "example", version: "1.0", status: "pending", attestation_state: "unknown" }],
});
let data = initial();
export function resetWorkspace() {
  data = initial();
}
/** Test hook: enable OIDC providers and pick the sign-in page mode. */
export function mockSignInPage(loginPage: LoginPageSettings, providers: { id: string; name: string }[] = []) {
  data.loginPage = loginPage;
  for (const { id, name } of providers)
    data.providers.set(id, {
      id,
      name,
      issuer_url: "https://sso.example.org",
      client_id: "arsenal",
      scopes: ["openid"],
      is_enabled: true,
      auto_create_users: true,
      pkce_enabled: true,
      map_groups_to_groups: false,
      attribute_mapping: {},
      has_secret: true,
    });
}
async function provider(request: Request, id: string) {
  const input = (await request.json()) as ProviderInput;
  const has_secret = input.client_secret === undefined ? !!data.providers.get(id)?.has_secret : !!input.client_secret;
  delete input.client_secret;
  const value = { ...input, has_secret, id };
  data.providers.set(id, value);
  return HttpResponse.json(value);
}
const project = (req: Request) => new URL(req.url).searchParams.get("projectKey") || undefined;
function documents<T extends { project_key?: string }>(
  path: string,
  store: () => Map<string, T>,
  name: (doc: T) => string,
) {
  const save = async (request: Request) => {
    const doc = (await request.json()) as T;
    store().set(name(doc), { ...doc, project_key: project(request) ?? doc.project_key });
    return empty();
  };
  return [
    http.get(path, ({ request }) => {
      const result = [...store().values()].filter((d) => !project(request) || d.project_key === project(request));
      return HttpResponse.json(path === policies ? { result } : result);
    }),
    http.post(path, ({ request }) => save(request)),
    http.put(path + "/:name", ({ request }) => save(request)),
    http.delete(path + "/:name", ({ params }) => (store().delete(String(params.name)) ? empty() : missing())),
  ];
}
export const workspaceHandlers = [
  http.get("*/api/v1/system/config", () =>
    HttpResponse.json({ guest_access_enabled: false, ui: { hidden_nav_items: [], login_page: data.loginPage } }),
  ),
  http.get("*/api/v1/admin/settings/system", () => HttpResponse.json({ login_page: data.loginPage })),
  http.patch("*/api/v1/admin/settings/system", async ({ request }) => {
    const body = (await request.json()) as { login_page?: LoginPageSettings };
    if (!body.login_page) return HttpResponse.json({ message: "no setting to update" }, { status: 400 });
    data.loginPage = { mode: body.login_page.mode, sso_provider: body.login_page.sso_provider?.trim() || null };
    return HttpResponse.json({ login_page: data.loginPage });
  }),
  http.get("*/api/v1/auth/sso/providers", () =>
    HttpResponse.json(
      [...data.providers.values()]
        .filter((p) => p.is_enabled)
        .map(({ id, name }) => ({
          id,
          name,
          provider_type: "oidc",
          login_url: "/api/v1/auth/sso/oidc/" + id + "/login",
        })),
    ),
  ),
  http.get(oidc, () => HttpResponse.json([...data.providers.values()])),
  http.post(oidc, ({ request }) => provider(request, crypto.randomUUID())),
  http.put(oidc + "/:id", ({ request, params }) => provider(request, String(params.id))),
  http.post(oidc + "/:id/groups", async ({ request, params }) => {
    if (!data.providers.get(String(params.id))?.map_groups_to_groups) return missing();
    return HttpResponse.json({
      id: crypto.randomUUID(),
      external_provider_id: params.id,
      ...((await request.json()) as { name: string }),
    });
  }),
  http.patch(oidc + "/:id/toggle", async ({ request, params }) => {
    const p = data.providers.get(String(params.id));
    if (!p) return missing();
    p.is_enabled = ((await request.json()) as { enabled: boolean }).enabled;
    return empty();
  }),
  http.delete(oidc + "/:id", ({ params }) => (data.providers.delete(String(params.id)) ? empty() : missing())),
  http.get("*/api/v1/repositories", () =>
    HttpResponse.json({
      items: [
        { id: repository, key: "libs-release-local", name: "libs-release-local", repo_type: "local", format: "maven" },
        { id: "30000000-0000-4000-8000-000000000003", key: "npm-remote", name: "npm-remote", repo_type: "remote", format: "npm" },
        { id: "40000000-0000-4000-8000-000000000004", key: "staging-local", name: "Staging", repo_type: "staging", format: "generic" },
      ],
      pagination: { page: 1, per_page: 200, total: 3, total_pages: 1 },
    }),
  ),
  http.get("*/api/v1/search/quick", ({ request }) => {
    const q = (new URL(request.url).searchParams.get("q") ?? "").toLowerCase();
    const results = [
      {
        id: artifact,
        type: "artifact",
        name: "example-1.0.jar",
        path: "com/example/example-1.0.jar",
        repository_key: "libs-release-local",
        version: "1.0",
      },
      {
        id: "10000000-0000-4000-8000-000000000009",
        type: "artifact",
        name: "demo-1.2.0.jar",
        path: "com/acme/demo/1.2.0/demo-1.2.0.jar",
        repository_key: "libs-release-local",
        version: "1.2.0",
      },
    ].filter((r) => !q || r.name.toLowerCase().includes(q) || r.path.toLowerCase().includes(q));
    return HttpResponse.json({
      results,
      items: results.map((r) => ({
        repository: r.repository_key,
        path: r.path,
        sha256: "a".repeat(64),
        size: 2048,
        quarantine: "released",
      })),
    });
  }),
  http.get(scans + "/scans", () => HttpResponse.json({ items: data.scans, total: data.scans.length })),
  http.post(scans + "/scan", async ({ request }) => {
    const target = (await request.json()) as { artifact_id?: string; repository_id?: string };
    data.scans.unshift({
      id: crypto.randomUUID(),
      artifact_id: target.artifact_id ?? artifact,
      repository_id: target.repository_id ?? repository,
      scan_type: "trivy",
      status: "queued",
      findings_count: 0,
      critical_count: 0,
      high_count: 0,
    });
    return HttpResponse.json({ message: "Demo scan", artifacts_queued: 1 });
  }),
  http.get(scans + "/scans/:id/findings", ({ params }) =>
    HttpResponse.json(params.id === "s1" ? { items: data.findings, total: 1 } : { items: [], total: 0 }),
  ),
  http.post(scans + "/findings/:id/acknowledge", () => {
    data.findings[0].is_acknowledged = true;
    return empty();
  }),
  http.delete(scans + "/findings/:id/acknowledge", () => {
    data.findings[0].is_acknowledged = false;
    return empty();
  }),
  http.get(sbom, () => HttpResponse.json(data.bills)),
  http.get(sbom + "/:id", ({ params }) => HttpResponse.json({ content: { id: params.id, components: [] } })),
  http.post(sbom, async ({ request }) => {
    const body = (await request.json()) as Pick<Bill, "artifact_id" | "format">;
    const bill = {
      ...body,
      id: crypto.randomUUID(),
      component_count: 0,
      license_count: 0,
      generated_at: new Date().toISOString(),
    };
    data.bills.push(bill);
    return HttpResponse.json(bill);
  }),
  http.post("*/xray/api/v1/reports", () =>
    HttpResponse.json({ reports: [...data.reports.values()], total_reports: data.reports.size }),
  ),
  http.post("*/xray/api/v1/reports/:kind", async ({ params, request }) => {
    const body = (await request.json()) as { name: string };
    const id = Math.max(0, ...data.reports.keys()) + 1;
    data.reports.set(id, {
      id,
      name: body.name,
      report_type: String(params.kind),
      status: "pending",
      number_of_rows: 0,
      total_artifacts: 0,
      num_of_processed_artifacts: 0,
    });
    return HttpResponse.json({ report_id: id, status: "pending" });
  }),
  http.post("*/xray/api/v1/reports/abort/:id", ({ params }) => {
    const r = data.reports.get(Number(params.id));
    if (!r) return missing();
    r.status = "aborted";
    return empty();
  }),
  http.delete("*/xray/api/v1/reports/:id", ({ params }) =>
    data.reports.delete(Number(params.id)) ? empty() : missing(),
  ),
  ...documents(
    policies,
    () => data.policies,
    (d) => d.name,
  ),
  ...documents(
    watches,
    () => data.watches,
    (d) => d.general_data.name,
  ),
  http.post("*/xray/api/v1/violations", () => HttpResponse.json({ violations: [], total_violations: 0 })),
  http.get(ignore, () => HttpResponse.json({ data: [...data.exceptions.values()], total_count: data.exceptions.size })),
  http.post(ignore, async ({ request }) => {
    const id = crypto.randomUUID();
    data.exceptions.set(id, { ...((await request.json()) as ExceptionRule), id });
    return empty();
  }),
  http.delete(ignore + "/:id", ({ params }) => (data.exceptions.delete(String(params.id)) ? empty() : missing())),
  http.get(staging, () => HttpResponse.json(data.staged)),
  http.post(staging + "/:id/approve", () => {
    data.staged[0].status = "approved";
    return empty();
  }),
  http.post(staging + "/:id/block", () => {
    data.staged[0].status = "blocked";
    return empty();
  }),
];
