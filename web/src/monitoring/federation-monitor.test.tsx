import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { filterStates, isStateFilter, lagShare, lagTone, nextPriority, sortStates } from "./federationMonitorModel";

const US = "https://arsenal-us.example.test/artifactory/libs-federated";
const OWN = "https://arsenal.example.test/artifactory/libs-federated";
const repoRows = async () => {
  const section = await screen.findByRole("region", { name: "Federated repositories" });
  const table = await within(section).findByRole("table");
  return within(table).getAllByRole("row").slice(1);
};
const monitored = (key: string) => state.fedMonitor.find((r) => r.repoKey === key)!;

describe("federation monitoring model", () => {
  const rows = [
    { repoKey: "b", status: "HEALTHY" },
    { repoKey: "a", status: "PAUSED" },
    { repoKey: "c", status: "ERROR" },
    { repoKey: "d", status: "LAGGING" },
  ];
  it("sorts worst first and filters by key and state", () => {
    expect(sortStates(rows).map((r) => r.repoKey)).toEqual(["c", "d", "a", "b"]);
    expect(filterStates(rows, " C ", undefined).map((r) => r.repoKey)).toEqual(["c"]);
    expect(filterStates(rows, "", "failing").map((r) => r.repoKey)).toEqual(["c"]);
    expect(isStateFilter("paused")).toBe(true);
    expect(isStateFilter("x")).toBe(false);
  });
  it("flips the priority and scales the lag bars", () => {
    expect(nextPriority("HIGH")).toBe("STANDARD");
    expect(nextPriority(undefined)).toBe("HIGH");
    expect(lagShare(50, 100)).toBe(50);
    expect(lagShare(1, 10_000)).toBe(2);
    expect(lagShare(0, 100)).toBe(0);
    expect(lagShare(5, 0)).toBe(0);
    expect(lagTone(1000)).toBe("success");
    expect(lagTone(95_000)).toBe("warning");
    expect(lagTone(7_200_000)).toBe("critical");
  });
});

describe("federation status dashboard", () => {
  it("opens from Monitoring and shows states, repositories, lag, unavailable mirrors and deployments", async () => {
    const { router } = renderApp("/admin/monitoring");
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/monitoring/federation"));
    expect(await screen.findByRole("heading", { name: "Federation status", level: 1 })).toBeInTheDocument();
    const summary = await screen.findByRole("region", { name: "Federated repositories per state" });
    expect(await within(summary).findByRole("button", { name: /In sync\s*1/ })).toBeInTheDocument();
    expect(within(summary).getByRole("button", { name: /Failing\s*1/ })).toBeInTheDocument();
    // Worst first, linked to the drill-down.
    const rows = await repoRows();
    expect(rows.map((r) => within(r).getAllByRole("cell")[0].textContent)).toEqual([
      "npm-federated",
      "libs-federated",
      "helm-federated",
      "docker-federated",
    ]);
    expect(within(rows[1]).getByRole("link", { name: "libs-federated" })).toHaveAttribute(
      "href",
      "/admin/monitoring/federation/libs-federated/connections",
    );
    expect(within(rows[1]).getByText("Lagging")).toBeInTheDocument();
    expect(within(rows[1]).getByText("2 min")).toBeInTheDocument();
    // Unavailable mirrors banner, lag bars and the per-deployment table.
    const banner = await screen.findByText("2 mirrors are unavailable");
    expect(banner.closest("[role=alert]")).toHaveTextContent(`libs-federated: ${US}`);
    const lag = screen.getByRole("region", { name: "Most lagging mirrors" });
    expect(await within(lag).findByRole("progressbar", { name: /^npm-federated to .*: 2 hr$/ })).toBeInTheDocument();
    const deployments = screen.getByRole("region", { name: "Remote deployments" });
    expect(await within(deployments).findByText("https://arsenal-us.example.test")).toBeInTheDocument();
    expect(within(deployments).getByText("1,512")).toBeInTheDocument();
  });

  it("filters by state from the summary tiles and by key", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/monitoring/federation");
    const summary = await screen.findByRole("region", { name: "Federated repositories per state" });
    await user.click(await within(summary).findByRole("button", { name: /Paused/ }));
    await waitFor(() => expect(router.state.location.search).toBe("?status=paused"));
    expect((await repoRows()).map((r) => within(r).getAllByRole("cell")[0].textContent)).toEqual(["helm-federated"]);
    expect(screen.getByText("1 of 4 repositories")).toBeInTheDocument();
    await user.click(within(summary).getByRole("button", { name: /Paused/ }));
    await waitFor(() => expect(router.state.location.search).toBe(""));
    await user.type(screen.getByPlaceholderText("Filter by repository key"), "docker");
    await waitFor(async () => expect(await repoRows()).toHaveLength(1));
    await user.clear(screen.getByPlaceholderText("Filter by repository key"));
    await user.type(screen.getByPlaceholderText("Filter by repository key"), "nothing");
    expect(await screen.findByText("No federated repository matches the filters.")).toBeInTheDocument();
  });

  it("honours the project scope", async () => {
    renderApp("/admin/monitoring/federation?project=beta");
    await waitFor(async () => expect((await repoRows()).map((r) => within(r).getAllByRole("cell")[0].textContent)).toEqual(["npm-federated"]));
    expect(screen.getByRole("link", { name: "npm-federated" })).toHaveAttribute(
      "href",
      "/admin/monitoring/federation/npm-federated/connections?project=beta",
    );
  });

  it("sets the priority at once and rolls back on failure", async () => {
    const user = userEvent.setup();
    renderApp("/admin/monitoring/federation");
    const flag = await screen.findByRole("button", { name: "High priority for libs-federated" });
    expect(flag).toHaveAttribute("aria-pressed", "false");
    expect(screen.getByRole("button", { name: "High priority for docker-federated" })).toHaveAttribute("aria-pressed", "true");
    await user.click(flag);
    expect(await screen.findByText("Priority of libs-federated set to High.")).toBeInTheDocument();
    expect(monitored("libs-federated").priority).toBe("HIGH");
    expect(state.federationCalls).toContain("priority:libs-federated:HIGH");
    expect(screen.getByRole("button", { name: "High priority for libs-federated" })).toHaveAttribute("aria-pressed", "true");

    server.use(
      http.put("*/artifactory/api/federation/prioritization/:key", () =>
        HttpResponse.json({ errors: [{ status: 500, message: "Priority store unavailable" }] }, { status: 500 }),
      ),
    );
    await user.click(screen.getByRole("button", { name: "High priority for docker-federated" }));
    const repos = screen.getByRole("region", { name: "Federated repositories" });
    expect(await within(repos).findByRole("alert")).toHaveTextContent("Priority store unavailable");
    await waitFor(() => expect(screen.getByRole("button", { name: "High priority for docker-federated" })).toHaveAttribute("aria-pressed", "true"));
  });

  it("refreshes everything with Refresh", async () => {
    const user = userEvent.setup();
    renderApp("/admin/monitoring/federation");
    await repoRows();
    monitored("helm-federated").status = "HEALTHY";
    await user.click(screen.getByRole("button", { name: "Refresh" }));
    const summary = screen.getByRole("region", { name: "Federated repositories per state" });
    expect(await within(summary).findByRole("button", { name: /In sync\s*2/ })).toBeInTheDocument();
  });

  it("shows an empty state with a way to create one", async () => {
    state.fedMonitor = [];
    state.fedDeployments = [];
    renderApp("/admin/monitoring/federation");
    expect(await screen.findByText("No federated repositories")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "New federated repository" })).toHaveAttribute("href", "/admin/repositories/new/federated");
    expect(await screen.findByText("No mirror is behind.")).toBeInTheDocument();
    expect(await screen.findByText("This site is not connected to other deployments.")).toBeInTheDocument();
    expect(screen.queryByText(/mirrors are unavailable/)).not.toBeInTheDocument();
  });

  it("shows errors with a retry", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/federation/status/stateList", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "Federation service down" }] }, { status: 500 }) : undefined,
      ),
    );
    const user = userEvent.setup();
    renderApp("/admin/monitoring/federation");
    const section = await screen.findByRole("region", { name: "Federated repositories" });
    expect(await within(section).findByRole("alert")).toHaveTextContent("Federation service down");
    fail = false;
    await user.click(within(section).getByRole("button", { name: "Retry" }));
    expect(await repoRows()).toHaveLength(4);
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp("/admin/monitoring/federation");
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("shows Dutch labels", async () => {
    renderApp("/admin/monitoring/federation", "nl");
    expect(await screen.findByRole("heading", { name: "Federatiestatus", level: 1 })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Hoge prioriteit voor libs-federated" })).toBeInTheDocument();
  });
});

describe("federation connections", () => {
  const PAGE = "/admin/monitoring/federation/libs-federated/connections";
  const region = (name: string) => screen.findByRole("region", { name });

  it("shows tasks, metadata status, members and connections", async () => {
    renderApp(PAGE);
    expect(await screen.findByRole("heading", { name: "Federation connections of libs-federated", level: 1 })).toBeInTheDocument();
    expect(await screen.findByText("Binary tasks in progress")).toBeInTheDocument();
    expect(screen.getByText("Metadata events")).toBeInTheDocument();
    const members = await region("Members");
    const own = (await within(members).findByText(OWN)).closest("tr")!;
    expect(within(own).getByText("Current")).toBeInTheDocument();
    expect(within(own).queryByRole("button")).not.toBeInTheDocument();
    const us = within(members).getByText(US).closest("tr")!;
    expect(within(us).getByText("Failing")).toBeInTheDocument();
    const connections = await region("Metadata event connections");
    expect(within(connections).getAllByRole("row")).toHaveLength(4);
    expect(screen.getByRole("link", { name: "Federation status" })).toHaveAttribute("href", "/admin/monitoring/federation");
  });

  it("opens a connection's details in a drawer and returns focus", async () => {
    const user = userEvent.setup();
    renderApp(PAGE);
    await user.click(await screen.findByRole("button", { name: `Details of the connection to ${US}` }));
    const drawer = await screen.findByRole("complementary", { name: "Connection" });
    expect(within(drawer).getByText("Connection refused")).toBeInTheDocument();
    expect(within(drawer).getByText("310")).toBeInTheDocument();
    await waitFor(() => expect(within(drawer).getAllByRole("button")[0]).toHaveFocus());
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("complementary", { name: "Connection" })).not.toBeInTheDocument());
    await waitFor(() => expect(screen.getByRole("button", { name: `Details of the connection to ${US}` })).toHaveFocus());
  });

  it("reconnects one member or all of them", async () => {
    const user = userEvent.setup();
    renderApp(PAGE);
    await user.click(await screen.findByRole("button", { name: `Reconnect ${US}` }));
    expect(await screen.findByText(`Reconnecting ${US}.`)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Reconnect all members" }));
    expect(await screen.findByText("Reconnecting every member.")).toBeInTheDocument();
    expect(state.federationCalls).toEqual([`reconnect:libs-federated:${US}`, "reconnect:libs-federated"]);
  });

  it("replays one failure and deletes the rest after confirming", async () => {
    const user = userEvent.setup();
    renderApp(PAGE);
    await user.click(await screen.findByRole("button", { name: "Replay org/acme/app/1.0/app-1.0.jar" }));
    expect(await screen.findByText("1 failed binary tasks queued again.")).toBeInTheDocument();
    const failures = await region("Failed binary tasks");
    await waitFor(() => expect(within(failures).queryByText("org/acme/app/1.0/app-1.0.jar")).not.toBeInTheDocument());
    await user.click(within(failures).getByRole("button", { name: "Delete all" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Delete 1 failed binary tasks?" });
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("1 failed binary tasks deleted.")).toBeInTheDocument();
    expect(await within(failures).findByText("No failed binary tasks.")).toBeInTheDocument();
    expect(within(failures).queryByRole("button", { name: "Replay all" })).not.toBeInTheDocument();
    expect(state.federationCalls).toEqual(["replay:libs-federated:f1", "delete:libs-federated:f2"]);
  });

  it("asks before deleting one failure and can be cancelled", async () => {
    const user = userEvent.setup();
    renderApp(PAGE);
    await user.click(await screen.findByRole("button", { name: "Delete org/acme/app/1.1/app-1.1.jar" }));
    const confirm = await screen.findByRole("alertdialog");
    await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
    expect(state.federationCalls).toEqual([]);
    expect(monitored("libs-federated").failures).toHaveLength(2);
  });

  it("shows server errors of an action", async () => {
    server.use(
      http.post("*/artifactory/api/federation/reconnect", () =>
        HttpResponse.json({ errors: [{ status: 502, message: "Member did not answer" }] }, { status: 502 }),
      ),
    );
    const user = userEvent.setup();
    renderApp(PAGE);
    await user.click(await screen.findByRole("button", { name: "Reconnect all members" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Member did not answer");
  });

  it("shows an error for an unknown repository and empty tables", async () => {
    renderApp("/admin/monitoring/federation/nope/connections");
    expect(await screen.findByRole("alert")).toHaveTextContent("Repository nope does not exist");
    expect(screen.getByRole("link", { name: "Federation status" })).toBeInTheDocument();
  });

  it("shows empty tables for a paused repository", async () => {
    renderApp("/admin/monitoring/federation/helm-federated/connections");
    expect(await screen.findByText("No metadata event connections.")).toBeInTheDocument();
    expect(await screen.findByText("No failed binary tasks.")).toBeInTheDocument();
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp(PAGE);
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Reconnect all members" })).not.toBeInTheDocument();
  });
});
