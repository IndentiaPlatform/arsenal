import { screen, waitFor, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { webhookState } from "../mocks/webhooks";
import { renderApp } from "../test/render";
import {
  canTest,
  deliveryRows,
  draftOf,
  draftProblems,
  emptyDraft,
  eventLabel,
  headerPairs,
  lastPerWebhook,
  prettyBody,
  toggleEvent,
  toSubscription,
  webhookRows,
  withDomain,
  type WebhookDraft,
} from "./model";

const LIST = "/admin/webhooks";

async function fill(user: UserEvent, el: HTMLElement, text: string) {
  await user.clear(el);
  if (text) {
    await user.click(el);
    await user.paste(text);
  }
}
const listRegion = () => screen.findByRole("region", { name: "Webhooks" });
const rowOf = async (name: string) => {
  const region = await listRegion();
  return waitFor(() => {
    const row = within(region)
      .queryAllByRole("row")
      .find((r) => within(r).queryByRole("link", { name }));
    if (!row) throw new Error(`No webhook row ${name}`);
    return row;
  });
};
const valid = (patch: Partial<WebhookDraft> = {}): WebhookDraft => ({ ...emptyDraft(), key: "hook", url: "https://a.test/x", events: ["deployed"], anyLocal: true, ...patch });

describe("webhooks model", () => {
  it("reads a stored subscription into a draft without secrets", () => {
    const d = draftOf({
      key: "k",
      enabled: false,
      event_filter: { domain: "build", event_types: ["uploaded", ""], criteria: { selectedBuilds: ["b1"], includePatterns: ["x/**"] } },
      handlers: [{ handler_type: "custom-webhook", url: "https://a.test", method: "put", http_headers: [{ name: "A", value: "1" }], secrets: [{ name: "token" }], payload: "{}" }],
    });
    expect(d).toMatchObject({ kind: "custom", key: "k", enabled: false, method: "PUT", domain: "build", events: ["uploaded"], builds: ["b1"], include: ["x/**"], payload: "{}" });
    expect(d.headers).toEqual([{ name: "A", value: "1" }]);
    expect(d.secrets).toEqual([{ name: "token", value: "", stored: true }]);
    expect(draftOf({ key: "x", event_filter: { domain: "nope" } }).domain).toBe("artifact");
  });

  it("writes a predefined subscription, keeping unknown fields and the stored secret", () => {
    const base = { key: "k", project_key: "alpha", extra: 1, handlers: [{ handler_type: "webhook", url: "u", secret: "old", future: true }] };
    const body = toSubscription(valid({ key: "k", headers: [{ name: " X ", value: "1" }, { name: "", value: "" }], proxy: " p1 " }), base, "beta");
    expect(body).toMatchObject({ key: "k", extra: 1, project_key: "alpha", enabled: true });
    expect(body.handlers?.[0]).toEqual({ future: true, url: "https://a.test/x", proxy: "p1", handler_type: "webhook", use_secret_for_signing: false, custom_http_headers: [{ name: "X", value: "1" }] });
    expect(body.event_filter).toEqual({
      domain: "artifact",
      event_types: ["deployed"],
      criteria: { anyLocal: true, anyRemote: false, anyFederated: false, repoKeys: [], includePatterns: [], excludePatterns: [] },
    });
    expect(toSubscription(valid({ secret: "s" }), undefined, "beta")).toMatchObject({ project_key: "beta", handlers: [{ secret: "s" }] });
  });

  it("writes a custom subscription with new and stored secrets", () => {
    const d = valid({
      kind: "custom",
      domain: "release_bundle_v2",
      events: ["release_bundle_v2_completed"],
      anyBundle: true,
      bundles: ["ignored"],
      method: "PUT",
      payload: "{}",
      secrets: [
        { name: "old", value: "", stored: true },
        { name: "new", value: "v", stored: false },
      ],
    });
    const h = toSubscription(d).handlers?.[0];
    expect(h).toMatchObject({ handler_type: "custom-webhook", method: "PUT", payload: "{}", secrets: [{ name: "old" }, { name: "new", value: "v" }] });
    expect(toSubscription(d).event_filter?.criteria).toMatchObject({ anyReleaseBundle: true, selectedReleaseBundles: [] });
    expect(toSubscription({ ...d, domain: "user", events: ["locked"] }).event_filter?.criteria).toEqual({});
  });

  it("checks the draft", () => {
    expect(draftProblems(valid())).toEqual({});
    expect(draftProblems(valid({ key: "" })).key).toBe("required");
    expect(draftProblems(valid({ key: "1a" })).key).toBe("invalid");
    expect(draftProblems(valid({ key: "Hook" }), ["hook"]).key).toBe("taken");
    expect(draftProblems(valid({ url: "" })).url).toBe("required");
    expect(draftProblems(valid({ url: "ftp://a" })).url).toBe("invalid");
    expect(draftProblems(valid({ url: "nope" })).url).toBe("invalid");
    expect(draftProblems(valid({ proxy: "a b" })).proxy).toBe("invalid");
    expect(draftProblems(valid({ events: [] })).events).toBe("required");
    expect(draftProblems(valid({ anyLocal: false })).criteria).toBe("required");
    expect(draftProblems(valid({ anyLocal: false, repoKeys: ["r"] })).criteria).toBeUndefined();
    expect(draftProblems(valid({ domain: "build", events: ["uploaded"] })).criteria).toBe("required");
    expect(draftProblems(valid({ domain: "user", events: ["locked"], anyLocal: false })).criteria).toBeUndefined();
    expect(draftProblems(valid({ headers: [{ name: "a b", value: "" }] })).headers).toBe("invalid");
    expect(draftProblems(valid({ headers: [{ name: "A", value: "" }, { name: "a", value: "" }] })).headers).toBe("duplicate");
    expect(draftProblems(valid({ kind: "custom", secrets: [{ name: "x", value: "", stored: false }] })).secrets).toBe("invalid");
    expect(draftProblems(valid({ kind: "custom", secrets: [{ name: "x", value: "", stored: true }, { name: "X", value: "1", stored: false }] })).secrets).toBe("duplicate");
    expect(canTest(draftProblems(valid({ key: "", events: [] })))).toBe(true);
    expect(canTest(draftProblems(valid({ url: "" })))).toBe(false);
  });

  it("switches domains and toggles events", () => {
    expect(withDomain(valid({ events: ["deployed", "deleted"] }), "docker").events).toEqual(["deleted"]);
    expect(toggleEvent(["a"], "b", true)).toEqual(["a", "b"]);
    expect(toggleEvent(["a"], "a", true)).toEqual(["a"]);
    expect(toggleEvent(["a", "b"], "a", false)).toEqual(["b"]);
    expect(eventLabel("release_bundle_v2_promotion_failed")).toBe("failed");
    expect(eventLabel("release_bundle_v2_started")).toBe("started");
  });

  it("lists rows of the scope and the last delivery per webhook", () => {
    const subs = [
      { key: "b", project_key: "alpha" },
      { key: "a", enabled: false, handlers: [{ handler_type: "custom-webhook", url: "u" }] },
    ];
    expect(webhookRows(subs).map((r) => r.key)).toEqual(["a", "b"]);
    expect(webhookRows(subs)[0]).toMatchObject({ kind: "custom", enabled: false, url: "u" });
    expect(webhookRows(subs, "alpha").map((r) => r.key)).toEqual(["b"]);
    const rows = deliveryRows([
      { subscription_key: "a", status: "failed", timestamp: "2026-01-02T00:00:00Z" },
      { id: "x", subscription_key: "a", status: "success", timestamp: "2026-01-01T00:00:00Z" },
      { subscription_key: "b", status: "weird", timestamp: 5, project_key: "alpha" },
    ]);
    expect(rows.map((r) => r.status)).toEqual(["failure", "success", "unknown"]);
    expect(lastPerWebhook(rows).map((r) => [r.key, r.status])).toEqual([
      ["a", "failure"],
      ["b", "unknown"],
    ]);
    expect(deliveryRows(rows, "alpha")).toHaveLength(1);
    expect(headerPairs({ A: "1" })).toEqual([{ name: "A", value: "1" }]);
    expect(headerPairs([{ name: "B", value: "2" }])).toEqual([{ name: "B", value: "2" }]);
    expect(headerPairs(undefined)).toEqual([]);
    expect(prettyBody('{"a":1}')).toBe('{\n  "a": 1\n}');
    expect(prettyBody("plain")).toBe("plain");
    expect(prettyBody({ b: 2 })).toBe('{\n  "b": 2\n}');
    expect(prettyBody("")).toBe("");
  });
});

describe("webhooks list", () => {
  it("lists every webhook with its project when all projects are shown", async () => {
    renderApp(LIST);
    const row = await rowOf("deploy-notify");
    expect(row).toHaveTextContent("Global");
    expect(row).toHaveTextContent("Predefined");
    expect(row).toHaveTextContent("https://hooks.example.test/deploy");
    expect(row).toHaveTextContent("Enabled");
    expect(await rowOf("alpha-builds")).toHaveTextContent("alpha");
    expect(await rowOf("user-locked")).toHaveTextContent("Disabled");
    expect(screen.getByRole("columnheader", { name: /Project/ })).toBeInTheDocument();
    expect(screen.getByText("3 webhooks")).toBeInTheDocument();
  });

  it("lists only the project's own webhooks in a project scope", async () => {
    renderApp(`${LIST}?project=alpha`);
    await rowOf("alpha-builds");
    expect(screen.queryByRole("link", { name: "deploy-notify" })).not.toBeInTheDocument();
    expect(screen.queryByRole("columnheader", { name: /Project/ })).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "New webhook" })).toHaveAttribute("href", "/admin/webhooks/new?project=alpha");
  });

  it("shows an empty state", async () => {
    renderApp(`${LIST}?project=gamma`);
    expect(await screen.findByText("Project gamma has no webhooks yet")).toBeInTheDocument();
  });

  it("shows an error with retry", async () => {
    let fail = true;
    server.use(http.get("*/event/api/v1/subscriptions", () => (fail ? HttpResponse.json({ errors: [{ status: 500, message: "Event service down" }] }, { status: 500 }) : HttpResponse.json([]))));
    const user = userEvent.setup();
    renderApp(LIST);
    expect(await screen.findByRole("alert")).toHaveTextContent("Event service down");
    fail = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("No webhooks yet")).toBeInTheDocument();
  });

  it("deletes after confirmation and shows a refusal in the dialog", async () => {
    const user = userEvent.setup();
    renderApp(LIST);
    await rowOf("deploy-notify");
    server.use(http.delete("*/event/api/v1/subscriptions/:key", () => HttpResponse.json({ errors: [{ status: 409, message: "Webhook is locked" }] }, { status: 409 }), { once: true }));
    await user.click(screen.getByRole("button", { name: "Delete webhook deploy-notify" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Delete webhook" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Webhook is locked");
    await user.click(within(dialog).getByRole("button", { name: "Delete webhook" }));
    expect(await screen.findByText("Webhook deploy-notify was deleted.")).toBeInTheDocument();
    expect(webhookState.calls).toContain("delete:deploy-notify");
    await waitFor(() => expect(screen.queryByRole("link", { name: "deploy-notify" })).not.toBeInTheDocument());
  });

  it("is listed in the administration sidebar and is for administrators only", async () => {
    renderApp(LIST);
    expect(await screen.findByRole("button", { name: "Webhooks" })).toBeInTheDocument();
  });

  it("refuses non-administrators", async () => {
    state.isAdmin = false;
    renderApp(LIST);
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("link", { name: "New webhook" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp(LIST, "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Webhooks" })).toBeInTheDocument();
    expect(await screen.findByRole("tab", { name: "Probleemoplossing" })).toBeInTheDocument();
    expect((await rowOf("deploy-notify")).textContent).toContain("Globaal");
  });
});

describe("webhook editor", () => {
  it("creates a predefined webhook after checking the fields and a test", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(`${LIST}/new?project=alpha`);
    const form = await screen.findByRole("form", { name: "Webhook" });
    expect(within(form).getByText("This webhook belongs to project alpha.")).toBeInTheDocument();
    const test = within(form).getByRole("button", { name: "Test" });
    expect(test).toBeDisabled();

    await fill(user, within(form).getByLabelText("Name"), "deploy-notify");
    expect(await within(form).findByText("A webhook with this name already exists.")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Name"), "alpha-deploys");
    await fill(user, within(form).getByLabelText("Target URL"), "ftp://x");
    expect(await within(form).findByText("Enter an http or https URL.")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Target URL"), "https://hooks.example.test/alpha");

    await user.click(within(form).getByRole("button", { name: "Create" }));
    expect(await within(form).findByText("Pick at least one event type.")).toBeInTheDocument();
    expect(within(form).getByText(/Pick what sends events/)).toBeInTheDocument();
    expect(webhookState.calls).toEqual([]);

    await user.click(within(form).getByRole("checkbox", { name: "Deployed" }));
    await user.click(within(form).getByRole("switch", { name: "Any local repository" }));
    const include = within(form).getByLabelText("Include patterns");
    await user.type(include, "org/**{Enter}");
    await user.click(within(form).getByRole("button", { name: "Add header" }));
    await fill(user, within(form).getByLabelText("Header name 1"), "X-Team");
    await fill(user, within(form).getByLabelText("Header value 1"), "alpha");
    await fill(user, within(form).getByLabelText("Secret"), "s3cret");

    await user.click(test);
    expect(await screen.findByText("The test payload was delivered (HTTP 200).")).toBeInTheDocument();
    expect(webhookState.lastTest?.handlers?.[0]).toMatchObject({ url: "https://hooks.example.test/alpha", secret: "s3cret" });

    await user.click(within(form).getByRole("button", { name: "Create" }));
    expect(await screen.findByText("Webhook alpha-deploys was created.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(LIST);
    expect(router.state.location.search).toBe("?project=alpha");
    const created = webhookState.subscriptions.find((s) => s.key === "alpha-deploys");
    expect(created).toMatchObject({
      project_key: "alpha",
      event_filter: { domain: "artifact", event_types: ["deployed"], criteria: { anyLocal: true, includePatterns: ["org/**"] } },
      handlers: [{ handler_type: "webhook", secret: "s3cret", custom_http_headers: [{ name: "X-Team", value: "alpha" }] }],
    });
  });

  it("shows a failed test and a refused create, keeping the draft", async () => {
    const user = userEvent.setup();
    renderApp(`${LIST}/new`);
    const form = await screen.findByRole("form", { name: "Webhook" });
    await user.click(within(form).getByRole("radio", { name: "Custom" }));
    expect(within(form).getByLabelText("HTTP method")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Name"), "blocked-hook");
    await fill(user, within(form).getByLabelText("Target URL"), "https://unreachable.example.test/");
    await user.selectOptions(within(form).getByLabelText("Event source"), "user");
    expect(within(form).getByText("Every event of this source is sent.")).toBeInTheDocument();
    await user.click(within(form).getByRole("checkbox", { name: "Locked" }));
    await user.click(within(form).getByRole("button", { name: "Test" }));
    expect(await screen.findByText("The test payload could not be delivered: Connection refused")).toBeInTheDocument();

    await fill(user, within(form).getByLabelText("Target URL"), "https://blocked.example.test/");
    await user.click(within(form).getByRole("button", { name: "Create" }));
    expect(await screen.findByText("Target URL is not allowed")).toBeInTheDocument();
    expect(within(form).getByLabelText("Name")).toHaveValue("blocked-hook");
  });

  it("edits a webhook, keeping the stored secret when left empty", async () => {
    const user = userEvent.setup();
    renderApp(`${LIST}/deploy-notify`);
    const form = await screen.findByRole("form", { name: "Webhook" });
    expect(within(form).getByLabelText("Name")).toHaveAttribute("readonly");
    expect(within(form).getByRole("radio", { name: "Predefined" })).toBeDisabled();
    expect(within(form).getByRole("checkbox", { name: "Deleted" })).toBeChecked();
    expect(within(form).getByLabelText("Header value 1")).toHaveValue("release");
    expect(within(form).getByText("Leave empty to keep the stored secret.")).toBeInTheDocument();
    await user.click(within(form).getByRole("switch", { name: "Enabled" }));
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Webhook deploy-notify was saved.")).toBeInTheDocument();
    expect(webhookState.calls).toEqual(["update:deploy-notify"]);
    const saved = webhookState.subscriptions.find((s) => s.key === "deploy-notify")!;
    expect(saved.enabled).toBe(false);
    expect(saved.handlers?.[0]).not.toHaveProperty("secret");
  });

  it("replaces a stored secret of a custom webhook with its own call", async () => {
    const user = userEvent.setup();
    renderApp(`${LIST}/alpha-builds?project=alpha`);
    const form = await screen.findByRole("form", { name: "Webhook" });
    expect(within(form).getByLabelText("Payload template")).toHaveValue('{"build":"{{.data.build_name}}"}');
    expect(within(form).getByText("Stored, value hidden")).toBeInTheDocument();
    await user.click(within(form).getByRole("button", { name: "Replace value of secret token" }));
    const value = within(form).getByLabelText("New value of token");
    expect(value).toHaveFocus();
    await user.type(value, "t0ken");
    await user.click(within(form).getByRole("button", { name: "Save value" }));
    expect(await screen.findByText("The value of secret token was replaced.")).toBeInTheDocument();
    expect(webhookState.secretValues["alpha-builds/token"]).toBe("t0ken");

    await user.click(within(form).getByRole("button", { name: "Add secret" }));
    await fill(user, within(form).getByLabelText("Secret name 2"), "extra");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(await within(form).findByText(/A secret needs a name/)).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Secret value 2"), "v");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Webhook alpha-builds was saved.")).toBeInTheDocument();
    expect(webhookState.subscriptions.find((s) => s.key === "alpha-builds")?.handlers?.[0]?.secrets).toEqual([{ name: "token" }, { name: "extra", value: "v" }]);
  });

  it("shows an error when the webhook cannot be read", async () => {
    renderApp(`${LIST}/missing`);
    expect(await screen.findByRole("alert")).toHaveTextContent("Webhook 'missing' not found");
    expect(screen.getByRole("link", { name: "Back to webhooks" })).toHaveAttribute("href", LIST);
  });
});

describe("webhook troubleshooting", () => {
  const open = async () => {
    renderApp(`${LIST}?tab=troubleshooting`);
    return screen.findByRole("region", { name: "Troubleshooting" });
  };

  it("lists the last delivery per webhook and drills into all events", async () => {
    const user = userEvent.setup();
    const region = await open();
    const rows = await within(region).findAllByRole("row");
    expect(rows).toHaveLength(3);
    expect(rows[1]).toHaveTextContent("alpha-builds");
    expect(rows[2]).toHaveTextContent("deploy-notify");
    expect(rows[2]).toHaveTextContent("Failed");
    expect(rows[2]).toHaveTextContent("502");

    await user.click(within(rows[2]!).getByRole("button", { name: /All events of deploy-notify/ }));
    expect(await within(region).findByRole("heading", { name: "Events of deploy-notify" })).toBeInTheDocument();
    await waitFor(() => expect(within(region).getAllByRole("row")).toHaveLength(3));
    await user.selectOptions(within(region).getByLabelText("Status"), "success");
    await waitFor(() => expect(within(region).getAllByRole("row")).toHaveLength(2));
    expect(within(region).getAllByRole("row")[1]).toHaveTextContent("Delivered");
    await user.click(within(region).getByRole("button", { name: "Back to last events" }));
    expect(await within(region).findByText(/The last delivery of each webhook/)).toBeInTheDocument();
  });

  it("opens a delivery in a drawer with request, response, event and error", async () => {
    const user = userEvent.setup();
    const region = await open();
    const view = await within(region).findByRole("button", { name: /View deleted event of/ });
    await user.click(view);
    const drawer = await screen.findByRole("complementary", { name: "deploy-notify: deleted" });
    expect(within(drawer).getByText("Receiver answered 502 Bad Gateway")).toBeInTheDocument();
    await user.click(within(drawer).getByRole("tab", { name: "Response" }));
    expect(await within(drawer).findByText("Bad gateway")).toBeInTheDocument();
    await user.click(within(drawer).getByRole("tab", { name: "Request" }));
    expect(await within(drawer).findByText("https://hooks.example.test/deploy")).toBeInTheDocument();
    expect(within(drawer).getByLabelText("Request body")).toHaveTextContent('"event_type": "deleted"');
    await user.click(within(drawer).getByRole("tab", { name: "Event" }));
    expect(await within(drawer).findByLabelText("Raw event")).toHaveTextContent("app-0.9.jar");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("complementary", { name: "deploy-notify: deleted" })).not.toBeInTheDocument());
    await waitFor(() => expect(within(region).getByRole("button", { name: /View deleted event of/ })).toHaveFocus());
  });

  it("shows only the project's deliveries and an empty state", async () => {
    renderApp(`${LIST}?tab=troubleshooting&project=gamma`);
    expect(await screen.findByText("No deliveries yet")).toBeInTheDocument();
  });

  it("shows an error with retry", async () => {
    server.use(http.get("*/event/api/v1/troubleshooting", () => HttpResponse.json({ errors: [{ status: 503, message: "Log unavailable" }] }, { status: 503 })));
    const region = await open();
    expect(await within(region).findByRole("alert")).toHaveTextContent("Log unavailable");
    expect(within(region).getByRole("button", { name: "Retry" })).toBeInTheDocument();
  });
});
