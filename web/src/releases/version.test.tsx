import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { lifecycle } from "../api";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  activityStatus,
  contentGraph,
  gatePassed,
  matchesReleasable,
  releasables,
  specOf,
  tabsOf,
  tagProblem,
  timelineEvents,
  versionTab,
} from "./versionModel";

const PAGE = "/release-bundles/arsenal-release/1.2.0?project=alpha";
/** The page has loaded (the heading alone also shows while loading). */
const heading = async () => {
  await screen.findByRole("heading", { level: 1, name: "arsenal-release 1.2.0" });
  await screen.findByRole("tab", { name: "Timeline" });
};
const feed = async () => (await screen.findAllByRole("button", { pressed: false })).filter((b) => b.closest("li"));
const sidebar = () => screen.getByRole("complementary", { name: "Version details" });

describe("release bundle version model", () => {
  it("picks the tab of the URL, falling back to the timeline", () => {
    expect(versionTab("graph", false)).toBe("graph");
    expect(versionTab("graph", true)).toBe("timeline");
    expect(versionTab(null, false)).toBe("timeline");
    expect(tabsOf(true)).toEqual(["timeline", "content", "evidence", "properties"]);
  });

  it("orders creation, promotions and rollbacks newest first", () => {
    const events = timelineEvents(
      { release_bundle_version: "1", created: "2026-01-01T00:00:00Z", created_by: "a", status: "COMPLETED" },
      [
        { environment: "DEV", created: "2026-01-02T00:00:00Z", status: "COMPLETED", evaluations: [{ name: "g", decision: "FAIL" }, { name: "" }] },
        { environment: "QA", source_environment: "DEV", created_millis: Date.parse("2026-01-03T00:00:00Z"), type: "rollback", messages: [{ message: "m" }, {}] },
      ],
      ["boom"],
    );
    expect(events.map((e) => [e.kind, e.target])).toEqual([
      ["rollback", "QA"],
      ["promotion", "DEV"],
      ["created", undefined],
    ]);
    expect(events[0].time).toBe("2026-01-03T00:00:00.000Z");
    expect(events[0].messages).toEqual(["m"]);
    expect(events[1].evaluations).toEqual([{ name: "g", decision: "FAIL" }]);
    expect(events[2].messages).toEqual(["boom"]);
    expect(gatePassed({ name: "g", decision: "FAIL" })).toBe(false);
    expect(gatePassed({ name: "g" })).toBe(true);
    expect(activityStatus("failed")).toBe("error");
    expect(activityStatus("PROCESSING")).toBe("running");
    expect(activityStatus("pending")).toBe("queued");
    expect(activityStatus(undefined)).toBe("done");
  });

  it("groups files into releasables and builds the content graph", () => {
    const items = releasables([
      { path: "r/a.jar", package_name: "a", package_version: "1", package_type: "maven", source_build: { name: "ci", number: "2" }, evidence_count: 1, evidence_verified: true },
      { path: "r/a.pom", package_name: "a", package_version: "1", package_type: "maven", source_build: { name: "ci", number: "2" }, evidence_count: 1 },
      { path: "r/b/notes.txt" },
      { path: "r/c.tgz", package_name: "c", source_release_bundle: { name: "base", version: "3" } },
      { path: "" },
    ]);
    expect(items.map((r) => [r.name, r.version, r.files.length, r.evidence, r.verified])).toEqual([
      ["a", "1", 2, 2, false],
      ["c", undefined, 1, 0, false],
      ["notes.txt", undefined, 1, 0, false],
    ]);
    expect(matchesReleasable(items[0], "CI")).toBe(true);
    expect(matchesReleasable(items[1], "base")).toBe(true);
    expect(matchesReleasable(items[2], "maven")).toBe(false);
    const root = contentGraph("app", "1.0", items);
    expect(root.label).toBe("app 1.0");
    expect(root.children.map((n) => [n.kind, n.label])).toEqual([
      ["build", "ci #2"],
      ["source-bundle", "base 3"],
      ["direct", ""],
    ]);
    expect(root.children[0].children[0].children.map((n) => n.kind)).toEqual(["evidence"]);
  });

  it("rebuilds the creation spec and checks tags", () => {
    expect(specOf({ release_bundle_name: "a", release_bundle_version: "1", project_key: "p", source_type: "aql", source: { aql: "items.find()" } })).toEqual({
      release_bundle_name: "a",
      release_bundle_version: "1",
      project: "p",
      source_type: "aql",
      source: { aql: "items.find()" },
    });
    expect(specOf({ release_bundle_version: "1" }).source).toEqual({});
    expect(tagProblem(" ok ")).toBeUndefined();
    expect(tagProblem("")).toBeUndefined();
    expect(tagProblem("a b")).toBe("spaces");
    expect(tagProblem("x".repeat(129))).toBe("length");
  });

  it("reads the version calls", async () => {
    server.use(
      http.get("*/lifecycle/api/v2/promotion/records/:name/:version", () => HttpResponse.json({})),
      http.get("*/lifecycle/api/v2/release_bundle/received/:name/:version/artifacts", () => HttpResponse.json({})),
    );
    expect(await lifecycle.promotionRecords("a", "1")).toEqual([]);
    expect(await lifecycle.receivedArtifacts("a", "1")).toEqual([]);
  });
});

describe("release bundle version page", () => {
  it("shows the details, the signing key and the timeline newest first", async () => {
    renderApp(PAGE);
    await heading();
    expect(screen.getByRole("tab", { name: "Timeline" })).toHaveAttribute("aria-selected", "true");
    const side = sidebar();
    expect(await within(side).findByText("release-gpg · GPG · verified")).toBeInTheDocument();
    expect(within(side).getByText("Completed")).toBeInTheDocument();
    expect(within(side).getByText("QA")).toBeInTheDocument();
    expect(within(side).getByText("alpha-release-bundles-v2")).toBeInTheDocument();
    expect(within(side).getByText("candidate")).toBeInTheDocument();
    const events = await feed();
    expect(events.map((b) => b.textContent?.split(/\d/)[0])).toEqual(["Promoted to QA", "Promoted to DEV", "Version created"]);
    expect(events[0]).toHaveTextContent("dev · Completed");
  });

  it("opens an event in a drawer with stages, gate results and an evidence link", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(PAGE);
    const [qa] = await feed();
    await user.click(qa);
    const drawer = await screen.findByRole("complementary", { name: "Promoted to QA" });
    expect(within(drawer).getByText("DEV")).toBeInTheDocument();
    expect(within(drawer).getByText("Ready for QA")).toBeInTheDocument();
    expect(within(drawer).getByText("no-critical-findings")).toBeInTheDocument();
    expect(within(drawer).getAllByText("Passed")).toHaveLength(2);
    expect(within(drawer).getByRole("button", { name: /Close/ })).toHaveFocus();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("complementary", { name: "Promoted to QA" })).not.toBeInTheDocument());
    expect(qa).toHaveFocus();
    await user.click(qa);
    await user.click(await screen.findByRole("button", { name: "View evidence" }));
    await waitFor(() => expect(router.state.location.search).toContain("tab=evidence"));
    expect(router.state.location.search).toContain("evidence=ev-qa-120");
    expect(await screen.findByRole("complementary", { name: "Evidence qa-approval" })).toBeInTheDocument();
  });

  it("keeps the creation on the timeline when promotions fail, with a retry", async () => {
    const user = userEvent.setup();
    state.brokenVersion = ["promotions:arsenal-release/1.2.0"];
    renderApp(PAGE);
    const alert = await screen.findByText(/Promotions could not be loaded/);
    expect((await feed()).map((b) => b.textContent?.split(/\d/)[0])).toEqual(["Version created"]);
    state.brokenVersion = [];
    await user.click(within(alert.closest("p")!).getByRole("button", { name: "Retry" }));
    await waitFor(async () => expect(await feed()).toHaveLength(3));
  });

  it("edits, rejects and removes the tag", async () => {
    const user = userEvent.setup();
    renderApp(PAGE);
    await heading();
    await user.click(screen.getByRole("button", { name: "Edit tag" }));
    const input = screen.getByRole("textbox", { name: "Tag" });
    expect(input).toHaveFocus();
    await user.clear(input);
    await user.type(input, "two words");
    expect(screen.getByText("A tag cannot contain spaces.")).toBeInTheDocument();
    await user.clear(input);
    await user.type(input, "release-candidate{Enter}");
    expect(await screen.findByText("Tag set to release-candidate.")).toBeInTheDocument();
    expect(state.versionCalls).toEqual(["tag:arsenal-release/1.2.0:release-candidate"]);
    expect(await within(sidebar()).findByText("release-candidate")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Edit tag" }));
    await user.click(screen.getByRole("button", { name: "Remove tag" }));
    expect(await screen.findByText("Tag removed.")).toBeInTheDocument();
    expect(state.versionCalls).toContain("untag:arsenal-release/1.2.0");
    expect(await within(sidebar()).findByText("No tag")).toBeInTheDocument();
  });

  it("shows a tag refusal in the form", async () => {
    const user = userEvent.setup();
    server.use(http.put("*/lifecycle/api/v2/release_bundle/records/:name/:version/tag", () => HttpResponse.json({ errors: [{ message: "Tag is locked" }] }, { status: 403 })));
    renderApp(PAGE);
    await heading();
    await user.click(screen.getByRole("button", { name: "Edit tag" }));
    await user.type(screen.getByRole("textbox", { name: "Tag" }), "-x{Enter}");
    expect(await screen.findByRole("alert")).toHaveTextContent("Tag is locked");
  });

  it("lists the content with sources and evidence, searchable", async () => {
    const user = userEvent.setup();
    renderApp(`${PAGE}&tab=content`);
    const table = await screen.findByRole("table");
    const rows = within(table).getAllByRole("row").slice(1);
    expect(rows.map((r) => within(r).getAllByRole("cell")[0].textContent)).toEqual(["arsenal/webdocker", "org.acme:demomaven", "release-notes.txt"]);
    expect(within(rows[1]).getByRole("link", { name: "org.acme:demo" })).toHaveAttribute("href", "/packages/maven/org.acme%3Ademo/1.2.0?project=alpha");
    expect(within(rows[1]).getByRole("link", { name: "Build arsenal-ci #42" })).toHaveAttribute("href", "/builds/arsenal-ci/42?project=alpha");
    expect(within(rows[1]).getByText("2 evidence, verified")).toBeInTheDocument();
    expect(within(rows[0]).getByText("1 evidence, not all verified")).toBeInTheDocument();
    expect(within(rows[2]).getByText("Added directly")).toBeInTheDocument();
    await user.type(screen.getByRole("textbox", { name: "Search content" }), "docker");
    await waitFor(() => expect(within(table).getAllByRole("row")).toHaveLength(2));
    expect(screen.getByText("1 of 3 releasables")).toBeInTheDocument();
  });

  it("shows the content graph with new-tab links to builds and bundles", async () => {
    renderApp("/release-bundles/arsenal-release/1.1.0?project=alpha&tab=graph");
    const link = await screen.findByRole("link", { name: /Bundle platform 7\.0\.0/ });
    expect(link).toHaveAttribute("target", "_blank");
    expect(link).toHaveAttribute("href", "/release-bundles/platform/7.0.0?project=alpha");
    expect(screen.getAllByText("arsenal-release 1.1.0").length).toBeGreaterThan(1);
    expect(screen.getByText("core 7.0.0")).toBeInTheDocument();
  });

  it("shows the spec as JSON, and offers only a download when it is too large", async () => {
    const first = renderApp(`${PAGE}&tab=spec`);
    expect(await screen.findByText(/"source_type": "builds"/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Download JSON" })).toBeInTheDocument();
    first.unmount();
    state.bundleDetails["arsenal-release/1.2.0"].source = { artifacts: Array.from({ length: 1000 }, (_, i) => ({ path: `r/f${i}` })) };
    renderApp(`${PAGE}&tab=spec`);
    expect(await screen.findByText(/The spec is too large to show/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Download JSON" })).toBeInTheDocument();
  });

  it("adds, edits and deletes properties", async () => {
    const user = userEvent.setup();
    renderApp(`${PAGE}&tab=properties`);
    expect(await screen.findByText("REL-14")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Add property" }));
    let dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByRole("textbox", { name: "Name" }), "owner");
    await user.type(within(dialog).getByRole("textbox", { name: "Values" }), "x");
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(within(dialog).getByText(/already has that property/)).toBeInTheDocument();
    await user.clear(within(dialog).getByRole("textbox", { name: "Name" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Name" }), "region");
    await user.clear(within(dialog).getByRole("textbox", { name: "Values" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Values" }), "eu, us");
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Property region saved.")).toBeInTheDocument();
    expect(await screen.findByText("us")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Edit owner" }));
    dialog = await screen.findByRole("dialog");
    const values = within(dialog).getByRole("textbox", { name: "Values" });
    await user.clear(values);
    await user.type(values, "platform-team{Enter}");
    expect(await screen.findByText("platform-team")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Delete ticket" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(screen.queryByText("REL-14")).not.toBeInTheDocument());
    expect(state.versionCalls).toEqual([
      "patch:arsenal-release/1.2.0:set=region",
      "patch:arsenal-release/1.2.0:set=owner",
      "patch:arsenal-release/1.2.0:delete=ticket",
    ]);
  });

  it("rolls a version back from its stage after confirmation (admin)", async () => {
    const user = userEvent.setup();
    renderApp(PAGE);
    await heading();
    await user.click(screen.getByRole("button", { name: "Actions" }));
    await user.click(await screen.findByRole("menuitem", { name: "Roll back from QA…" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Roll back version 1.2.0 from QA?" });
    await user.click(within(dialog).getByRole("button", { name: "Roll back" }));
    expect(await screen.findByText("Version 1.2.0 was rolled back from QA.")).toBeInTheDocument();
    expect(state.versionCalls).toEqual(["rollback:arsenal-release/1.2.0:QA"]);
    await waitFor(() => expect(within(sidebar()).getByText("DEV")).toBeInTheDocument());
    expect((await feed())[0]).toHaveTextContent("Rolled back from QA to DEV");
  });

  it("deletes a version and returns to the bundle with a notice (admin)", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/release-bundles/arsenal-release/1.1.0-rc.1?project=alpha");
    expect(await screen.findByRole("alert")).toHaveTextContent("Build arsenal-ci number 40 was not found");
    await user.click(screen.getByRole("button", { name: "Actions" }));
    expect(await screen.findByRole("menuitem", { name: "Roll back (not promoted yet)" })).toHaveAttribute("aria-disabled", "true");
    await user.click(screen.getByRole("menuitem", { name: "Delete version…" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Delete version" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/release-bundles/arsenal-release"));
    expect(await screen.findByText("Version 1.1.0-rc.1 was deleted.")).toBeInTheDocument();
    expect(state.versionCalls).toEqual(["delete:arsenal-release/1.1.0-rc.1"]);
  });

  it("hides Actions from non-admins", async () => {
    state.isAdmin = false;
    renderApp(PAGE);
    await heading();
    await screen.findByText("release-gpg · GPG · verified");
    expect(screen.queryByRole("button", { name: "Actions" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Edit tag" })).toBeInTheDocument();
  });

  it("shows a received version with its own tabs, files and read-only properties", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles/partner-sdk/3.1.0?tab=graph");
    await screen.findByRole("heading", { level: 1, name: "partner-sdk 3.1.0" });
    await screen.findByRole("tab", { name: "Timeline" });
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["Timeline", "Content", "Evidence", "Properties"]);
    expect(screen.getByRole("tab", { name: "Timeline" })).toHaveAttribute("aria-selected", "true");
    expect(screen.queryByRole("button", { name: "Edit tag" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Content" }));
    expect(await screen.findByText("partner-sdk")).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Properties" }));
    expect(await screen.findByText("Properties of a received version are read-only here.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Add property" })).not.toBeInTheDocument();
  });

  it("says when content is still being created", async () => {
    renderApp("/release-bundles/platform/7.0.1?tab=content");
    expect(await screen.findByText("The version is still being created")).toBeInTheDocument();
  });

  it("shows not-found and error-with-retry states", async () => {
    const user = userEvent.setup();
    const first = renderApp("/release-bundles/arsenal-release/9.9.9?project=alpha");
    expect(await screen.findByText("Version 9.9.9 of arsenal-release was not found")).toBeInTheDocument();
    expect(screen.getByText("It may have been deleted, or it is not part of project alpha.")).toBeInTheDocument();
    first.unmount();
    state.brokenVersion = ["version:arsenal-release/1.2.0", "signature:arsenal-release/1.2.0"];
    renderApp(PAGE);
    expect(await screen.findByText("Version unavailable")).toBeInTheDocument();
    state.brokenVersion = ["signature:arsenal-release/1.2.0"];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    await heading();
    expect(await within(sidebar()).findByText("Unavailable")).toBeInTheDocument();
    state.brokenVersion = [];
    await user.click(within(sidebar()).getByRole("button", { name: "Retry" }));
    expect(await within(sidebar()).findByText("release-gpg · GPG · verified")).toBeInTheDocument();
  });

  it("is reached from the versions list", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles/arsenal-release?project=alpha");
    await user.click(await screen.findByRole("link", { name: "1.1.0" }));
    expect(await screen.findByRole("heading", { level: 1, name: "arsenal-release 1.1.0" })).toBeInTheDocument();
  });
});
