import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { lifecycle } from "../api";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  bundlePath,
  bundleRows,
  byLastActivity,
  createPath,
  distinct,
  groupIndex,
  isKnownStatus,
  matchesBundle,
  matchesVersion,
  statusVariant,
} from "./model";

const table = () => screen.findByRole("table");
const bodyRows = async () => within(await table()).getAllByRole("row").slice(1);
const firstCells = async () => (await bodyRows()).map((r) => within(r).getAllByRole("cell")[0].textContent);
/** Waits until no cell is still loading. */
const loaded = () => waitFor(async () => expect(within(await table()).queryByText("Loading…")).not.toBeInTheDocument());

describe("release bundles model", () => {
  it("merges created and received bundles once per project, by name", () => {
    const rows = bundleRows(
      [
        { release_bundle_name: "b", project_key: "alpha", release_bundle_version_latest: "2" },
        { release_bundle_name: "a" },
        { release_bundle_name: "" },
      ],
      [{ release_bundle_name: "b", project_key: "alpha" }, { release_bundle_name: "b" }],
    );
    expect(rows).toEqual([
      { name: "a", project: undefined, source: "created", latest: undefined, repository: undefined },
      { name: "b", project: undefined, source: "received", latest: undefined, repository: undefined },
      { name: "b", project: "alpha", source: "created", latest: "2", repository: undefined },
    ]);
  });

  it("filters on name, source, stage and status through the summaries", () => {
    const group = groupIndex([{ release_bundle_name: "app", stages: ["QA"], statuses: ["completed"] }]);
    const row = { name: "app", project: "alpha", source: "created" as const };
    expect(group(row)?.stages).toEqual(["QA"]);
    expect(matchesBundle({ ...row, name: "App" }, group(row), { q: " aP " })).toBe(true);
    expect(matchesBundle(row, group(row), { q: "", stage: "QA", status: "COMPLETED", source: "created" })).toBe(true);
    expect(matchesBundle(row, group(row), { q: "", stage: "PROD" })).toBe(false);
    expect(matchesBundle(row, group(row), { q: "", status: "FAILED" })).toBe(false);
    expect(matchesBundle(row, group(row), { q: "", source: "received" })).toBe(false);
    expect(matchesBundle(row, undefined, { q: "web" })).toBe(false);
    expect(distinct([{ release_bundle_name: "a", stages: ["QA", "DEV"] }, { release_bundle_name: "b", stages: ["QA"] }, { release_bundle_name: "c" }], (g) => g.stages)).toEqual(["DEV", "QA"]);
  });

  it("orders versions by last activity and names statuses and paths", () => {
    const list = [
      { release_bundle_version: "1.9.0", created: "2026-01-01T00:00:00Z" },
      { release_bundle_version: "1.10.0", created: "2026-01-01T00:00:00Z" },
      { release_bundle_version: "2.0.0", created: "2025-01-01T00:00:00Z", last_activity_time: "2026-02-01T00:00:00Z" },
      { release_bundle_version: "0.1.0" },
    ];
    expect([...list].sort(byLastActivity).map((v) => v.release_bundle_version)).toEqual(["2.0.0", "1.10.0", "1.9.0", "0.1.0"]);
    expect(matchesVersion({ release_bundle_version: "1.0", tag: "Stable" }, "stab")).toBe(true);
    expect(matchesVersion({ release_bundle_version: "1.0", current_stage: "PROD" }, "prod")).toBe(true);
    expect(matchesVersion({ release_bundle_version: "1.0" }, "2")).toBe(false);
    expect(statusVariant("completed")).toBe("success");
    expect(statusVariant("PROCESSING")).toBe("pending");
    expect(statusVariant("FAILED")).toBe("critical");
    expect(statusVariant(undefined)).toBe("neutral");
    expect(isKnownStatus("failed")).toBe(true);
    expect(isKnownStatus("ODD")).toBe(false);
    expect(bundlePath("a b", "1/2")).toBe("/release-bundles/a%20b/1%2F2");
    expect(createPath("builds")).toBe("/release-bundles/new?source=builds");
    expect(createPath("release_bundles", "app")).toBe("/release-bundles/new?source=release_bundles&name=app");
    expect(createPath(undefined)).toBe("/release-bundles/new");
  });

  it("reads the lifecycle answers", async () => {
    server.use(
      http.get("*/lifecycle/api/v2/release_bundle/groups", () => HttpResponse.json({ groups: [{ release_bundle_name: "x" }] })),
      http.get("*/lifecycle/api/v2/release_bundle/records/:name", () => HttpResponse.json({ release_bundles: [{ release_bundle_version: "1" }] })),
    );
    expect(await lifecycle.bundleGroups()).toEqual([{ release_bundle_name: "x" }]);
    expect(await lifecycle.bundleRecords("x")).toEqual({ versions: [{ release_bundle_version: "1" }], total: 1 });
  });
});

describe("release bundles page", () => {
  it("lists created and received bundles with project, versions, latest version and stages", async () => {
    renderApp("/release-bundles");
    expect(await screen.findByRole("heading", { name: "Release bundles" })).toBeInTheDocument();
    await loaded();
    const rows = await bodyRows();
    expect(rows.map((r) => within(r).getAllByRole("cell").map((c) => c.textContent))).toEqual([
      ["arsenal-release", "alpha", "Created here", "3", "1.2.0", "QAPROD"],
      ["partner-sdk", "default", "Received", "1", "3.1.0", "PROD"],
      ["platform", "default", "Created here", "2", "7.0.1", "DEV"],
    ]);
    // The received bundle's latest version comes from /latest.
    expect(within(rows[1]).getByRole("link", { name: "Open version 3.1.0 of partner-sdk" })).toHaveAttribute(
      "href",
      "/release-bundles/partner-sdk/3.1.0?project=default",
    );
    expect(within(rows[0]).getByRole("link", { name: "arsenal-release" })).toHaveAttribute("href", "/release-bundles/arsenal-release?project=alpha");
    expect(screen.getByText("3 release bundle(s), 6 version(s)")).toBeInTheDocument();
  });

  it("filters by stage, status, source and project from the URL and searches by name", async () => {
    const user = userEvent.setup();
    const first = renderApp("/release-bundles?stage=PROD");
    await table();
    expect(await firstCells()).toEqual(["arsenal-release", "partner-sdk"]);
    expect(screen.getByText(/4 version\(s\) \(of 3\)/)).toBeInTheDocument();
    first.unmount();

    const second = renderApp("/release-bundles?status=FAILED");
    await table();
    expect(await firstCells()).toEqual(["arsenal-release"]);
    second.unmount();

    const third = renderApp("/release-bundles?source=received");
    await table();
    expect(await firstCells()).toEqual(["partner-sdk"]);
    third.unmount();

    const fourth = renderApp("/release-bundles?project=alpha");
    await table();
    expect(await firstCells()).toEqual(["arsenal-release"]);
    fourth.unmount();

    renderApp("/release-bundles");
    await table();
    const search = screen.getByRole("textbox", { name: "Search release bundles" });
    await user.type(search, "plat");
    await waitFor(async () => expect(await firstCells()).toEqual(["platform"]));
    await user.type(search, "zzz");
    expect(await screen.findByText("No matching release bundles")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search and filters" }));
    expect(search).toHaveValue("");
    await waitFor(async () => expect(await bodyRows()).toHaveLength(3));
  });

  it("shows the empty project state with the create menu", async () => {
    state.projects.push({ project_key: "gamma", display_name: "Gamma" } as never);
    renderApp("/release-bundles?project=gamma");
    expect(await screen.findByText("Project gamma has no release bundles yet")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Create release bundle" })).toHaveLength(2);
  });

  it("shows error-with-retry, a failed received list and failed summaries", async () => {
    const user = userEvent.setup();
    state.brokenBundles = ["names", "received", "groups"];
    renderApp("/release-bundles");
    expect(await screen.findByText("Release bundles unavailable")).toBeInTheDocument();
    state.brokenBundles = ["received", "groups"];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    await table();
    // The retry reloads the list only; the received list and the summaries keep their own retry.
    expect(await firstCells()).toEqual(["arsenal-release", "platform"]);
    expect(await screen.findByText(/Received release bundles could not be loaded/)).toBeInTheDocument();
    expect(screen.getByText(/Version counts and stages could not be loaded/)).toBeInTheDocument();
    expect(within((await bodyRows())[0]).getByText("Unavailable")).toBeInTheDocument();
    expect(screen.getByText("2 release bundle(s)")).toBeInTheDocument();

    state.brokenBundles = [];
    const notice = screen.getByText(/Received release bundles could not be loaded/);
    await user.click(within(notice).getByRole("button", { name: "Retry" }));
    await waitFor(async () => expect(await firstCells()).toEqual(["arsenal-release", "partner-sdk", "platform"]));
  });

  it("marks a latest version that could not be loaded", async () => {
    state.brokenBundles = ["latest:partner-sdk"];
    renderApp("/release-bundles?source=received");
    await table();
    await waitFor(async () => expect(within((await bodyRows())[0]).getByText("Unavailable")).toBeInTheDocument());
  });

  it("opens the create wizard for a source, keeping the project", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/release-bundles?project=alpha");
    await table();
    await user.click(screen.getByRole("button", { name: "Create release bundle" }));
    for (const item of ["From builds", "From release bundles", "From artifacts"]) {
      expect(await screen.findByRole("menuitem", { name: item })).toBeInTheDocument();
    }
    await user.click(screen.getByRole("menuitem", { name: "From release bundles" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/release-bundles/new"));
    expect(router.state.location.search).toBe("?source=release_bundles&project=alpha");
  });

  it("is open to non-admins and redirects the section name", async () => {
    state.isAdmin = false;
    const { router } = renderApp("/release-lifecycle?project=alpha");
    await table();
    expect(router.state.location.pathname).toBe("/release-bundles");
    expect(router.state.location.search).toBe("?project=alpha");
    expect(screen.getByRole("button", { name: "Create release bundle" })).toBeInTheDocument();
  });
});

describe("release bundle versions", () => {
  it("lists versions with status, stage, tag, creator and last activity, newest activity first", async () => {
    renderApp("/release-bundles/arsenal-release?project=alpha");
    expect(await screen.findByRole("heading", { name: "arsenal-release" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Versions" })).toHaveAttribute("aria-selected", "true");
    const rows = await bodyRows();
    const cells = rows.map((r) => within(r).getAllByRole("cell").map((c) => c.textContent));
    expect(cells.map((c) => c.slice(0, 5))).toEqual([
      ["1.2.0Latest", "Completed", "QA", "candidate", "admin"],
      ["1.1.0", "Completed", "PROD", "stable", "admin"],
      ["1.1.0-rc.1", "Failed", "Not promoted", "—None", "admin"],
    ]);
    expect(await screen.findByText("3 version(s)")).toBeInTheDocument();
    expect(screen.getByText("Latest version:")).toHaveTextContent("1.2.0");
    expect(within(rows[0]).getByRole("link", { name: "1.2.0" })).toHaveAttribute("href", "/release-bundles/arsenal-release/1.2.0?project=alpha");
  });

  it("searches versions by tag and opens one with Enter", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/release-bundles/arsenal-release?project=alpha");
    await table();
    const search = screen.getByRole("textbox", { name: "Search versions" });
    await user.type(search, "stable");
    await waitFor(async () => expect(await bodyRows()).toHaveLength(1));
    expect(screen.getByText("1 of 3 version(s)")).toBeInTheDocument();
    await user.type(search, "x");
    expect(await screen.findByText("No matching versions")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    await waitFor(async () => expect(await bodyRows()).toHaveLength(3));
    (await bodyRows())[1].focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(router.state.location.pathname).toBe("/release-bundles/arsenal-release/1.1.0"));
    expect(router.state.location.search).toBe("?project=alpha");
  });

  it("offers Create version for the bundle", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/release-bundles/platform");
    await table();
    await user.click(screen.getByRole("button", { name: "Create version" }));
    await user.click(await screen.findByRole("menuitem", { name: "From builds" }));
    await waitFor(() => expect(router.state.location.search).toBe("?source=builds&name=platform"));
  });

  it("shows not-found, error-with-retry and empty states", async () => {
    const user = userEvent.setup();
    const first = renderApp("/release-bundles/missing");
    expect(await screen.findByText("Release bundle missing was not found")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "All release bundles" })).toHaveAttribute("href", "/release-bundles");
    first.unmount();

    state.brokenBundles = ["records:platform", "latest:platform"];
    const second = renderApp("/release-bundles/platform");
    expect(await screen.findByText("Versions unavailable")).toBeInTheDocument();
    state.brokenBundles = [];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await table()).toBeInTheDocument();
    second.unmount();

    state.brokenBundles = ["latest:platform"];
    const third = renderApp("/release-bundles/platform");
    await table();
    expect(await screen.findByText("The latest version could not be loaded.")).toBeInTheDocument();
    third.unmount();

    server.use(http.get("*/lifecycle/api/v2/release_bundle/records/:name", () => HttpResponse.json({ release_bundles: [] })));
    renderApp("/release-bundles/platform");
    expect(await screen.findByText("This release bundle has no versions")).toBeInTheDocument();
  });

  it("renders the Dutch strings", async () => {
    renderApp("/release-bundles/arsenal-release?project=alpha", "nl");
    await table();
    expect(screen.getByRole("tab", { name: "Versies" })).toBeInTheDocument();
    expect(screen.getAllByText("Voltooid")).toHaveLength(2);
  });
});
