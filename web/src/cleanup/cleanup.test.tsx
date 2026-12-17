import { screen, waitFor, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it, vi } from "vitest";
import { state } from "../mocks/handlers";
import { cleanupState } from "../mocks/cleanup";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  anyRunning,
  conditionSummary,
  filterPolicies,
  filterRuns,
  policyDraft,
  policyFromDraft,
  policyKind,
  policyProblems,
  readPolicies,
  readRuns,
  reportFileName,
  runState,
  scopedPolicies,
  stepValid,
} from "./model";

const PATH = "/admin/cleanup";

async function fill(user: UserEvent, el: HTMLElement, text: string) {
  await user.clear(el);
  if (text) {
    await user.click(el);
    await user.paste(text);
  }
}

const row = async (name: string) => (await screen.findByRole("link", { name })).closest("tr") as HTMLElement;

describe("cleanup model", () => {
  it("reads policies and runs from the views", () => {
    expect(policyKind({ policyType: "packages" })).toBe("packages");
    expect(policyKind({ policyType: "BUILD" })).toBe("builds");
    expect(policyKind({ policyType: "releaseBundles" })).toBe("bundles");
    expect(policyKind({ policyType: "archive" })).toBeUndefined();
    const rows = readPolicies({
      policies: [
        { key: "z", policyType: "builds" },
        { key: "a", policyType: "builds", projectKey: "p1", description: "Old CI" },
        { key: "m", policyType: "packages" },
        { key: "x", policyType: "archive" },
      ],
    });
    expect(rows.map((r) => `${r.kind}:${r.key}`)).toEqual(["packages:m", "builds:a", "builds:z"]);
    expect(readPolicies(null)).toEqual([]);
    expect(readPolicies([{ key: "k", policyType: "packages" }])).toHaveLength(1);
    expect(scopedPolicies(rows, "p1").map((r) => r.key)).toEqual(["a"]);
    expect(filterPolicies(rows, "ci", undefined).map((r) => r.key)).toEqual(["a"]);
    expect(filterPolicies(rows, "", "packages").map((r) => r.key)).toEqual(["m"]);

    const runs = readRuns({ runs: [{ runId: "1", startTime: "2026-01-01", policyKey: "a" }, { runId: "2", startTime: "2026-02-01", status: "RUNNING" }] });
    expect(runs.map((r) => r.runId)).toEqual(["2", "1"]);
    expect(anyRunning(runs)).toBe(true);
    expect(filterRuns(runs, "a").map((r) => r.runId)).toEqual(["1"]);
    // The backend's shape: `runViews`, numeric ids and epoch-millisecond times.
    const served = readRuns({ runViews: [{ runId: 7 as unknown as string, startTime: Date.UTC(2026, 0, 2) as unknown as string, status: "RUNNING" }] });
    expect(served).toEqual([expect.objectContaining({ runId: "7", startTime: "2026-01-02T00:00:00.000Z" })]);
    expect(["RUNNING", "COMPLETED", "failed", "STOPPED", "?"].map((status) => runState({ status }))).toEqual(["running", "completed", "failed", "stopped", "unknown"]);
    expect(reportFileName({ runId: "r/1", policyKey: "my policy" })).toBe("cleanup-my_policy-r_1.csv");
    expect(conditionSummary({ key: "k", searchCriteria: { createdBeforeInMonths: 6, lastDownloadedBeforeInMonths: "3", keepLastNBuilds: 2 } }, "builds")).toEqual({
      created: 6,
      downloaded: undefined,
      keep: 2,
    });
  });

  it("checks a draft step by step", () => {
    const d = policyDraft("packages");
    const p = policyProblems(d, [], true);
    expect(p).toEqual({ key: "required", include: "none", packageTypes: "none" });
    expect(stepValid(p, 0)).toBe(false);
    expect(stepValid(p, 2)).toBe(true);
    expect(policyProblems({ ...d, key: "-bad" }, [], true).key).toBe("pattern");
    expect(policyProblems({ ...d, key: "x".repeat(41) }, [], true).key).toBe("tooLong");
    expect(policyProblems({ ...d, key: "Old" }, ["old"], true).key).toBe("taken");
    expect(policyProblems({ ...d, key: "Old" }, ["old"], false).key).toBeUndefined();
    const b = { ...policyDraft("builds"), key: "b" };
    expect(policyProblems(b, [], true)).toEqual({});
    expect(policyProblems({ ...b, createdBeforeMonths: "" }, [], true)).toEqual({ conditions: "none" });
    expect(policyProblems({ ...b, createdBeforeMonths: "x", keepLast: "1.5", cronExp: "", itemsLimit: "0", durationMinutes: "a" }, [], true)).toEqual({
      createdBeforeMonths: "number",
      keepLast: "number",
      cronExp: "required",
      itemsLimit: "number",
      durationMinutes: "number",
    });
    expect(policyProblems({ ...policyDraft("packages"), key: "p", include: ["r"], packageTypes: ["npm"], createdBeforeMonths: "", lastDownloadedBeforeMonths: "2" }, [], true)).toEqual({});
  });

  it("builds the body over the stored policy", () => {
    const stored = { key: "k", policyType: "packages", enabled: true, cronExp: "0 0 1 * * ?", custom: 1, searchCriteria: { includeRepos: ["a"], packageTypes: ["npm"], extra: true } };
    const d = policyDraft("packages", stored);
    expect(d).toMatchObject({ key: "k", include: ["a"], includePackages: [], enabled: true, createdBeforeMonths: "" });
    const body = policyFromDraft({ ...d, lastDownloadedBeforeMonths: "4", itemsLimit: "100", projectKey: "p1" }, stored);
    expect(body).toEqual({
      key: "k",
      custom: 1,
      projectKey: "p1",
      cronExp: "0 0 1 * * ?",
      enabled: true,
      itemsLimit: 100,
      skipTrashcan: false,
      searchCriteria: {
        extra: true,
        includeRepos: ["a"],
        excludeRepos: [],
        packageTypes: ["npm"],
        includePackages: [],
        excludePackages: [],
        createdBeforeInMonths: 0,
        lastDownloadedBeforeInMonths: 4,
        keepLastNVersions: 0,
      },
    });
    const bundle = policyFromDraft({ ...policyDraft("bundles", undefined, "p2"), key: " rb ", excludePromotedEnvironments: ["PROD"], keepLast: "2" });
    expect(bundle).toMatchObject({
      key: "rb",
      projectKey: "p2",
      enabled: false,
      searchCriteria: { includedBundles: ["**"], excludedBundles: [], createdBeforeInMonths: 12, keepLastNVersions: 2, excludePromotedEnvironments: ["PROD"] },
    });
    expect(bundle.skipTrashcan).toBeUndefined();
    expect(policyFromDraft({ ...policyDraft("builds"), key: "b", allProjects: true }).searchCriteria).toMatchObject({ includeAllProjects: true, deleteArtifacts: false, keepLastNBuilds: 0 });
  });
});

describe("cleanup policies page", () => {
  it("lists policies, filters them in the URL and honours the project scope", async () => {
    const user = userEvent.setup();
    const view = renderApp(PATH);
    expect(await screen.findByRole("heading", { level: 1, name: "Cleanup policies" })).toBeInTheDocument();
    const snap = await row("old-snapshots");
    expect(within(snap).getByText("Packages")).toBeInTheDocument();
    expect(within(snap).getByText("older than 6 months · not downloaded for 6 months · keeps the last 3")).toBeInTheDocument();
    expect(within(snap).getByText("Global (no project)")).toBeInTheDocument();
    expect(within(await row("ci-builds")).getByText("alpha")).toBeInTheDocument();
    await fill(user, screen.getByLabelText("Filter by name or description"), "nobody");
    await waitFor(() => expect(screen.queryByRole("link", { name: "ci-builds" })).not.toBeInTheDocument());
    expect(view.router.state.location.search).toContain("q=nobody");
    await fill(user, screen.getByLabelText("Filter by name or description"), "");
    await user.selectOptions(screen.getByLabelText("Kind"), "builds");
    await waitFor(() => expect(screen.queryByRole("link", { name: "old-snapshots" })).not.toBeInTheDocument());
    await user.selectOptions(screen.getByLabelText("Kind"), "bundles");
    expect(await screen.findByText("Nothing matches the filter.")).toBeInTheDocument();
    view.unmount();

    renderApp(`${PATH}?project=alpha`);
    expect(await screen.findByRole("link", { name: "ci-builds" })).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "old-snapshots" })).not.toBeInTheDocument();
  });

  it("enables, dry runs, runs after confirming and deletes a policy", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await user.click(await screen.findByRole("switch", { name: "Policy ci-builds enabled" }));
    expect(await screen.findByText("Policy ci-builds enabled.")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("switch", { name: "Policy ci-builds enabled" })).toBeChecked());
    expect(cleanupState.calls).toContain("POST builds/ci-builds/enablement=true");

    await user.click(screen.getByRole("button", { name: "Dry run of old-snapshots" }));
    expect(await screen.findByText(/Dry run of old-snapshots started/)).toBeInTheDocument();
    expect(cleanupState.calls).toContain("PUT packages/old-snapshots/run?dry");

    await user.click(screen.getByRole("button", { name: "Run old-snapshots now" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Run old-snapshots now?" });
    await user.click(within(confirm).getByRole("button", { name: "Run now" }));
    expect(await screen.findByText("Policy old-snapshots is running.")).toBeInTheDocument();
    expect(cleanupState.calls).toContain("PUT packages/old-snapshots/run");

    await user.click(screen.getByRole("button", { name: "Delete ci-builds" }));
    const del = await screen.findByRole("alertdialog", { name: "Delete policy ci-builds?" });
    await user.click(within(del).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Policy ci-builds deleted.")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("link", { name: "ci-builds" })).not.toBeInTheDocument());
  });

  it("keeps a refused run in its confirmation and shows a refused dry run", async () => {
    const user = userEvent.setup();
    cleanupState.runs.unshift({ runId: "busy", policyKey: "old-snapshots", policyType: "packages", status: "RUNNING", startTime: "2026-11-22T00:00:00Z" });
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "Dry run of old-snapshots" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Policy 'old-snapshots' is already running");
    await user.click(screen.getByRole("button", { name: "Run old-snapshots now" }));
    const confirm = await screen.findByRole("alertdialog");
    await user.click(within(confirm).getByRole("button", { name: "Run now" }));
    expect(await within(confirm).findByText("Policy 'old-snapshots' is already running")).toBeInTheDocument();
  });

  it("stops all runs and disables all policies after confirming", async () => {
    const user = userEvent.setup();
    cleanupState.runs.push({ runId: "run-3", policyKey: "old-snapshots", status: "RUNNING", startTime: "2026-11-22T03:00:00Z" });
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "Stop all runs" }));
    await user.click(within(await screen.findByRole("alertdialog", { name: "Stop every running cleanup?" })).getByRole("button", { name: "Stop all runs" }));
    expect(await screen.findByText("Every running cleanup was asked to stop.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Disable all policies" }));
    await user.click(within(await screen.findByRole("alertdialog", { name: "Disable every cleanup policy?" })).getByRole("button", { name: "Disable all policies" }));
    expect(await screen.findByText("Every cleanup policy is disabled.")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("switch", { name: "Policy old-snapshots enabled" })).not.toBeChecked());
    // One stop per running run (no stop-all route), then the packages-root forceDisableAll.
    expect(cleanupState.calls).toEqual(["PUT stop run-3", "PUT disableAll"]);
  });

  it("shows the empty state, and an error with retry", async () => {
    const user = userEvent.setup();
    let fail = true;
    server.use(http.get("*/artifactory/api/cleanup/policies/view", () => (fail ? HttpResponse.json({ errors: [{ status: 500, message: "Boom" }] }, { status: 500 }) : HttpResponse.json({ policies: [] }))));
    renderApp(PATH);
    expect(await screen.findByText("Boom")).toBeInTheDocument();
    fail = false;
    await user.click(screen.getByRole("button", { name: /retry/i }));
    expect(await screen.findByText("No cleanup policies")).toBeInTheDocument();
  });

  it("is hidden from non-admins and speaks Dutch", async () => {
    state.isAdmin = false;
    const view = renderApp(PATH);
    await waitFor(() => expect(screen.queryByRole("heading", { level: 1, name: "Cleanup policies" })).not.toBeInTheDocument());
    expect(screen.queryByRole("button", { name: "Stop all runs" })).not.toBeInTheDocument();
    view.unmount();
    state.isAdmin = true;
    renderApp(PATH, "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Opruimbeleid" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Proefrun van old-snapshots" })).toBeInTheDocument();
  });
});

describe("cleanup runs", () => {
  it("lists runs, filters by policy, shows a summary and downloads a report", async () => {
    const user = userEvent.setup();
    const create = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:x");
    vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
    const view = renderApp(`${PATH}?tab=runs`);
    const table = await screen.findByRole("table");
    expect(within(table).getByText("Completed")).toBeInTheDocument();
    expect(within(table).getByText("Failed")).toBeInTheDocument();
    expect(within(table).getByText("50 MB")).toBeInTheDocument();
    await user.selectOptions(screen.getByLabelText("Policy"), "ci-builds");
    await waitFor(() => expect(within(screen.getByRole("table")).queryByText("Completed")).not.toBeInTheDocument());
    expect(view.router.state.location.search).toContain("policy=ci-builds");
    await user.selectOptions(screen.getByLabelText("Policy"), "");

    await user.click(await screen.findByRole("button", { name: "Summary of run run-2" }));
    const dialog = await screen.findByRole("dialog", { name: "Run of old-snapshots" });
    expect(within(dialog).getByText(/Dry run started/)).toBeInTheDocument();
    expect(await within(dialog).findByText("libs-snapshot-local/org/old")).toBeInTheDocument();
    await user.keyboard("{Escape}");

    await user.click(screen.getByRole("button", { name: "Download the report of run run-2" }));
    await waitFor(() => expect(create).toHaveBeenCalled());
    vi.restoreAllMocks();

    await user.click(screen.getByRole("button", { name: "Summary of run run-1" }));
    expect(await screen.findByText("This run removed nothing.")).toBeInTheDocument();
  });

  it("follows a running run and says when a report cannot be downloaded", async () => {
    const user = userEvent.setup();
    cleanupState.runs = [{ runId: "r9", policyKey: "old-snapshots", policyType: "packages", status: "RUNNING", startTime: "2026-11-22T00:00:00Z" }];
    server.use(http.get("*/artifactory/api/cleanup/policies/runs/downloadReport", () => HttpResponse.json({ errors: [{ status: 404, message: "No report" }] }, { status: 404 })));
    renderApp(`${PATH}?tab=runs`);
    expect(await screen.findByText("Running")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Download the report of run r9" })).toBeDisabled();
    cleanupState.runs[0] = { ...cleanupState.runs[0], status: "COMPLETED", endTime: "2026-11-22T00:01:00Z", deletedItems: 3 };
    expect(await screen.findByText("Completed", undefined, { timeout: 7000 })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Download the report of run r9" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("The report of run r9 could not be downloaded: No report");
  }, 10000);

  it("shows that there are no runs", async () => {
    cleanupState.runs = [];
    renderApp(`${PATH}?tab=runs`);
    expect(await screen.findByText("No runs yet")).toBeInTheDocument();
  });
});

describe("cleanup policy editor", () => {
  it("creates a package policy step by step", async () => {
    const user = userEvent.setup();
    const view = renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "Create policy" }));
    await user.click(await screen.findByRole("menuitem", { name: "Packages" }));
    expect(await screen.findByRole("heading", { level: 1, name: "New cleanup policy: Packages" })).toBeInTheDocument();
    const next = () => screen.getByRole("button", { name: /Continue/ });
    expect(next()).toBeDisabled();
    await fill(user, screen.getByLabelText("Key"), "old-snapshots");
    expect(await screen.findByText("A policy with this key already exists.")).toBeInTheDocument();
    await fill(user, screen.getByLabelText("Key"), "npm-old");
    await fill(user, screen.getByLabelText("Description"), "Old npm");
    await user.click(next());

    expect(await screen.findAllByText("Add at least one.")).toHaveLength(2);
    expect(next()).toBeDisabled();
    await user.type(screen.getByLabelText("Repositories"), "npm-local{Enter}");
    await user.click(screen.getByRole("checkbox", { name: "npm" }));
    await user.click(next());

    await fill(user, screen.getByLabelText("Created more than … months ago"), "");
    expect(await screen.findByText(/Set at least one age condition/)).toBeInTheDocument();
    expect(next()).toBeDisabled();
    await fill(user, screen.getByLabelText("Not downloaded for … months"), "3");
    await fill(user, screen.getByLabelText("Always keep the last … versions"), "2");
    await user.click(next());

    await fill(user, screen.getByLabelText("Schedule (cron)"), "nonsense");
    expect(screen.getByRole("button", { name: /Create policy/ })).toBeDisabled();
    await fill(user, screen.getByLabelText("Schedule (cron)"), "0 0 4 * * ?");
    await user.click(screen.getByRole("switch", { name: "Enabled" }));
    await fill(user, screen.getByLabelText("Most items per run"), "500");
    await user.click(screen.getByRole("button", { name: /Create policy/ }));

    expect(await screen.findByText("Policy npm-old saved.")).toBeInTheDocument();
    expect(view.router.state.location.pathname).toBe(PATH);
    expect(await screen.findByRole("link", { name: "npm-old" })).toBeInTheDocument();
    expect(cleanupState.bodies.at(-1)).toMatchObject({
      key: "npm-old",
      description: "Old npm",
      cronExp: "0 0 4 * * ?",
      enabled: true,
      itemsLimit: 500,
      searchCriteria: { includeRepos: ["npm-local"], packageTypes: ["npm"], includePackages: ["**"], lastDownloadedBeforeInMonths: 3, keepLastNVersions: 2, createdBeforeInMonths: 0 },
    });
  });

  it("edits a build policy, keeps the key and shows a refusal with the draft kept", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await user.click(await screen.findByRole("link", { name: "Edit ci-builds" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Cleanup policy ci-builds" })).toBeInTheDocument();
    expect(screen.getByLabelText("Key")).toHaveAttribute("readonly");
    expect(screen.getByLabelText("Project")).toHaveValue("alpha");
    await user.click(screen.getByRole("button", { name: /Continue/ }));
    expect(await screen.findByText("ci-*")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Continue/ }));
    expect(screen.getByLabelText("Always keep the last … builds")).toHaveValue("10");
    await fill(user, screen.getByLabelText("Always keep the last … builds"), "5");
    await user.click(screen.getByRole("button", { name: /Continue/ }));

    server.use(http.put("*/artifactory/api/cleanup/builds/policies/ci-builds", () => HttpResponse.json({ errors: [{ status: 400, message: "Cron too frequent" }] }, { status: 400 }), { once: true }));
    await user.click(screen.getByRole("button", { name: /Save policy/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Cron too frequent");
    await user.click(screen.getByRole("button", { name: /Save policy/ }));
    expect(await screen.findByText("Policy ci-builds saved.")).toBeInTheDocument();
    expect(cleanupState.bodies.at(-1)).toMatchObject({ key: "ci-builds", projectKey: "alpha", searchCriteria: { includedBuilds: ["ci-*"], keepLastNBuilds: 5, deleteArtifacts: true } });
  });

  it("says when the policy or its kind cannot be read", async () => {
    const view = renderApp("/admin/cleanup/archive/x");
    expect(await screen.findByText('There is no cleanup policy kind "archive".')).toBeInTheDocument();
    view.unmount();
    renderApp("/admin/cleanup/packages/missing");
    expect(await screen.findByText("Policy 'missing' not found")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /retry/i })).toBeInTheDocument();
  });
});
