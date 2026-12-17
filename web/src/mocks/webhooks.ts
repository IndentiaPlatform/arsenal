/** msw handlers and state for webhooks (task 9.2): `/event/api/v1/subscriptions*` and `/event/api/v1/troubleshooting`. */
import { http, HttpResponse } from "msw";
import type { WebhookDelivery, WebhookSubscription } from "../api";

const err = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });

const seedSubscriptions = (): WebhookSubscription[] => [
  {
    key: "deploy-notify",
    description: "Tell the release channel about deployments",
    enabled: true,
    event_filter: { domain: "artifact", event_types: ["deployed", "deleted"], criteria: { anyLocal: true, anyRemote: false, anyFederated: false, repoKeys: [], includePatterns: ["org/**"], excludePatterns: [] } },
    handlers: [{ handler_type: "webhook", url: "https://hooks.example.test/deploy", use_secret_for_signing: true, custom_http_headers: [{ name: "X-Team", value: "release" }] }],
  },
  {
    key: "alpha-builds",
    description: "Start the alpha pipeline after a build upload",
    enabled: true,
    project_key: "alpha",
    event_filter: { domain: "build", event_types: ["uploaded"], criteria: { anyBuild: false, selectedBuilds: ["arsenal-ci"], includePatterns: [], excludePatterns: [] } },
    handlers: [
      {
        handler_type: "custom-webhook",
        url: "https://ci.example.test/trigger",
        method: "POST",
        payload: '{"build":"{{.data.build_name}}"}',
        http_headers: [{ name: "Authorization", value: "Bearer {{.secrets.token}}" }],
        secrets: [{ name: "token" }],
      },
    ],
  },
  {
    key: "user-locked",
    description: "",
    enabled: false,
    event_filter: { domain: "user", event_types: ["locked"], criteria: {} },
    handlers: [{ handler_type: "webhook", url: "https://security.example.test/locked" }],
  },
];

const seedDeliveries = (): WebhookDelivery[] => [
  {
    id: "ev-1",
    subscription_key: "deploy-notify",
    domain: "artifact",
    event_type: "deployed",
    status: "success",
    timestamp: "2026-11-20T09:15:00Z",
    request: { url: "https://hooks.example.test/deploy", method: "POST", headers: { "Content-Type": "application/json", "X-Team": "release" }, body: '{"domain":"artifact","event_type":"deployed","data":{"repo_key":"libs-release-local","path":"org/app/1.0/app-1.0.jar"}}' },
    response: { status_code: 200, headers: { "Content-Type": "text/plain" }, body: "ok" },
    event: { domain: "artifact", event_type: "deployed", data: { repo_key: "libs-release-local", path: "org/app/1.0/app-1.0.jar" } },
  },
  {
    id: "ev-2",
    subscription_key: "deploy-notify",
    domain: "artifact",
    event_type: "deleted",
    status: "failure",
    timestamp: "2026-11-21T14:02:00Z",
    request: { url: "https://hooks.example.test/deploy", method: "POST", headers: { "Content-Type": "application/json" }, body: '{"domain":"artifact","event_type":"deleted"}' },
    response: { status_code: 502, headers: { "Content-Type": "text/html" }, body: "Bad gateway" },
    event: { domain: "artifact", event_type: "deleted", data: { repo_key: "libs-release-local", path: "org/app/0.9/app-0.9.jar" } },
    error: "Receiver answered 502 Bad Gateway",
  },
  {
    id: "ev-3",
    subscription_key: "alpha-builds",
    project_key: "alpha",
    domain: "build",
    event_type: "uploaded",
    status: "success",
    timestamp: "2026-11-21T08:30:00Z",
    request: { url: "https://ci.example.test/trigger", method: "POST", headers: [{ name: "Authorization", value: "Bearer ****" }], body: '{"build":"arsenal-ci"}' },
    response: { status_code: 204, headers: {}, body: "" },
    event: { domain: "build", event_type: "uploaded", data: { build_name: "arsenal-ci", build_number: "42" } },
  },
];

export const webhookState = {
  subscriptions: seedSubscriptions(),
  deliveries: seedDeliveries(),
  /** Secret values set through the secret endpoint, by `key/name`. */
  secretValues: {} as Record<string, string>,
  /** Last body sent to the test call. */
  lastTest: undefined as WebhookSubscription | undefined,
  /** Calls in order (`create:key`, `update:key`, `delete:key`, `secret:key/name`, `test`). */
  calls: [] as string[],
};

export function resetWebhookState() {
  webhookState.subscriptions = seedSubscriptions();
  webhookState.deliveries = seedDeliveries();
  webhookState.secretValues = {};
  webhookState.lastTest = undefined;
  webhookState.calls = [];
}

/** Secrets are write-only: values are never returned. */
const masked = (s: WebhookSubscription): WebhookSubscription => ({
  ...s,
  handlers: s.handlers?.map(({ secret: _secret, ...h }) => ({ ...h, secrets: h.secrets?.map((x) => ({ name: x.name })) })),
});

export function webhookHandlers(isAdmin: () => boolean) {
  const find = (key: unknown) => webhookState.subscriptions.find((s) => s.key === key);
  return [
    http.get("*/event/api/v1/subscriptions", () => {
      if (!isAdmin()) return err(403, "Only an administrator can manage webhooks");
      return HttpResponse.json(webhookState.subscriptions.map(masked));
    }),
    http.post("*/event/api/v1/subscriptions/test", async ({ request }) => {
      if (!isAdmin()) return err(403, "Only an administrator can manage webhooks");
      const body = (await request.json()) as WebhookSubscription;
      webhookState.lastTest = body;
      webhookState.calls.push("test");
      const url = body.handlers?.[0]?.url ?? "";
      if (url.includes("unreachable")) return HttpResponse.json({ success: false, message: "Connection refused" });
      return HttpResponse.json({ success: true, status_code: 200 });
    }),
    http.get("*/event/api/v1/subscriptions/:key", ({ params }) => {
      if (!isAdmin()) return err(403, "Only an administrator can manage webhooks");
      const s = find(params.key);
      return s ? HttpResponse.json(masked(s)) : err(404, `Webhook '${String(params.key)}' not found`);
    }),
    http.post("*/event/api/v1/subscriptions", async ({ request }) => {
      if (!isAdmin()) return err(403, "Only an administrator can manage webhooks");
      const body = (await request.json()) as WebhookSubscription;
      if (find(body.key)) return err(409, `Webhook '${body.key}' already exists`);
      if (body.handlers?.[0]?.url?.includes("blocked")) return err(400, "Target URL is not allowed");
      webhookState.subscriptions.push(body);
      webhookState.calls.push(`create:${body.key}`);
      return new HttpResponse(null, { status: 201 });
    }),
    http.put("*/event/api/v1/subscriptions/:key/secrets/:name", async ({ params, request }) => {
      if (!isAdmin()) return err(403, "Only an administrator can manage webhooks");
      const s = find(params.key);
      if (!s?.handlers?.[0]?.secrets?.some((x) => x.name === params.name)) return err(404, `Secret '${String(params.name)}' not found`);
      webhookState.secretValues[`${String(params.key)}/${String(params.name)}`] = await request.text();
      webhookState.calls.push(`secret:${String(params.key)}/${String(params.name)}`);
      return new HttpResponse(null, { status: 204 });
    }),
    http.put("*/event/api/v1/subscriptions/:key", async ({ params, request }) => {
      if (!isAdmin()) return err(403, "Only an administrator can manage webhooks");
      const i = webhookState.subscriptions.findIndex((s) => s.key === params.key);
      if (i < 0) return err(404, `Webhook '${String(params.key)}' not found`);
      const body = (await request.json()) as WebhookSubscription;
      if (body.handlers?.[0]?.url?.includes("blocked")) return err(400, "Target URL is not allowed");
      webhookState.subscriptions[i] = body;
      webhookState.calls.push(`update:${String(params.key)}`);
      return new HttpResponse(null, { status: 204 });
    }),
    http.delete("*/event/api/v1/subscriptions/:key", ({ params }) => {
      if (!isAdmin()) return err(403, "Only an administrator can manage webhooks");
      if (!find(params.key)) return err(404, `Webhook '${String(params.key)}' not found`);
      webhookState.subscriptions = webhookState.subscriptions.filter((s) => s.key !== params.key);
      webhookState.calls.push(`delete:${String(params.key)}`);
      return new HttpResponse(null, { status: 204 });
    }),
    http.get("*/event/api/v1/troubleshooting", ({ request }) => {
      if (!isAdmin()) return err(403, "Only an administrator can manage webhooks");
      const key = new URL(request.url).searchParams.get("subscription_key");
      return HttpResponse.json({ events: webhookState.deliveries.filter((e) => !key || e.subscription_key === key) });
    }),
  ];
}
