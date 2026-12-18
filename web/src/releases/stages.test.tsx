import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { lifecycle, stages } from "../api";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  boardColumns,
  canPromote,
  hasProblem,
  latestPromotions,
  lifecycleStages,
  nextStage,
  promotionFailed,
  promotionProblems,
  promotionRunning,
  UNASSIGNED,
  type PromotionDraft,
} from "./stagesModel";

const BOARD = "/release-bundles/arsenal-release?project=alpha&tab=stages";
const board = async () => screen.findByRole("group", { name: "Stages board" });
const column = (name: string) => screen.getByRole("region", { name });
const card = (version: string) => screen.getByRole("button", { name: new RegExp(`^${version.replace(/\./g, "\\.")}\\b`) });
const draft = (d: Partial<PromotionDraft> = {}): PromotionDraft => ({ stage: "QA", signingKey: "", operation: "copy", include: [], exclude: [], overwrite: false, ...d });

describe("stages board model", () => {
  it("reads the promotable stages of either lifecycle shape", () => {
    expect(
      lifecycleStages({
        categories: [
          { category: "code", stages: ["PR"] },
          { category: "promote", stages: [{ name: "DEV" }, "QA", { name: " " }, "QA", { scope: "global" }] },
          { category: "PROMOTE", stages: ["PROD"] },
        ],
      }),
    ).toEqual(["DEV", "QA", "PROD"]);
    expect(lifecycleStages({ promote_stages: ["DEV"], release_stage: "PROD" })).toEqual(["DEV", "PROD"]);
    expect(lifecycleStages({})).toEqual([]);
    expect(lifecycleStages(undefined)).toEqual([]);
  });

  it("places versions in Unassigned, their stage, or a stage outside the lifecycle", () => {
    const cols = boardColumns(
      [
        { release_bundle_version: "1", current_stage: "QA" },
        { release_bundle_version: "2" },
        { release_bundle_version: "3", current_stage: "OLD" },
        { release_bundle_version: "4", current_stage: " " },
      ],
      ["DEV", "QA"],
    );
    expect(cols.map((c) => [c.id, c.outside, c.versions.map((v) => v.release_bundle_version)])).toEqual([
      [UNASSIGNED, false, ["2", "4"]],
      ["DEV", false, []],
      ["QA", false, ["1"]],
      ["OLD", true, ["3"]],
    ]);
  });

  it("finds the latest promotion of each version, the next stage and what blocks a promotion", () => {
    const latest = latestPromotions([
      { release_bundle_version: "1", environment: "DEV", created: "2026-01-01T00:00:00Z" },
      { release_bundle_version: "1", environment: "QA", created_millis: Date.parse("2026-01-02T00:00:00Z") },
      { release_bundle_version: "1", environment: "DEV", created: "2026-01-03T00:00:00Z", type: "ROLLBACK" },
      { environment: "X" },
    ]);
    expect([...latest.entries()].map(([v, p]) => [v, p.environment])).toEqual([["1", "QA"]]);
    expect(nextStage(["DEV", "QA"], undefined)).toBe("DEV");
    expect(nextStage(["DEV", "QA"], "DEV")).toBe("QA");
    expect(nextStage(["DEV", "QA"], "QA")).toBeUndefined();
    expect(nextStage(["DEV", "QA"], "OLD")).toBe("DEV");
    expect(canPromote({ status: "FAILED" })).toBe(false);
    expect(canPromote({})).toBe(true);
    expect(promotionProblems(draft({ stage: "" }))).toEqual({ stage: "required" });
    expect(promotionProblems(draft(), "QA")).toEqual({ stage: "current" });
    expect(promotionProblems(draft({ signingKey: "a b", include: ["r1", "r2"], exclude: ["r2"] }))).toEqual({ signingKey: "spaces", overlap: ["r2"] });
    expect(hasProblem(promotionProblems(draft()))).toBe(false);
    expect(promotionRunning(undefined)).toBe(true);
    expect(promotionRunning("completed")).toBe(false);
    expect(promotionFailed("REJECTED")).toBe(true);
  });
});

describe("stages and promotion API", () => {
  it("sends copy/move, async and the signing key; reads the status and the lifecycle", async () => {
    let seen: { url: URL; key: string | null; body: unknown } | undefined;
    server.use(
      http.post("*/lifecycle/api/v2/promotion/records/:name/:version", async ({ request }) => {
        seen = { url: new URL(request.url), key: request.headers.get("X-JFrog-Signing-Key-Name"), body: await request.json() };
        return HttpResponse.json({ created_millis: 5 }, { status: 202 });
      }),
    );
    await lifecycle.promote("a b", "1.0", { environment: "QA" }, { project: "alpha", operation: "move", signingKey: "k" });
    expect(seen?.url.pathname).toMatch(/\/promotion\/records\/a%20b\/1\.0$/);
    expect(Object.fromEntries(seen!.url.searchParams)).toEqual({ project: "alpha", operation: "move", async: "true" });
    expect(seen?.key).toBe("k");
    expect(seen?.body).toEqual({ environment: "QA" });
    await lifecycle.promote("a", "1", { environment: "QA" });
    expect(seen?.url.searchParams.get("operation")).toBe("copy");
    expect(seen?.key).toBeNull();
    expect(lifecycleStages(await stages.lifecycle("alpha"))).toEqual(["DEV", "QA", "alpha-UAT", "PROD"]);
    expect(lifecycleStages(await stages.lifecycle())).toEqual(["DEV", "QA", "PROD"]);
  });
});

describe("stages board", () => {
  it("shows a column per stage plus Unassigned with version cards, tags and promotion dates", async () => {
    renderApp(BOARD);
    await board();
    expect(screen.getByRole("tab", { name: "Stages board", selected: true })).toBeInTheDocument();
    expect(within(column("Unassigned")).getByRole("button", { name: /1\.1\.0-rc\.1/ })).toHaveTextContent("Failed");
    expect(within(column("QA")).getByRole("button", { name: /^1\.2\.0/ })).toHaveTextContent(/candidate/i);
    expect(within(column("QA")).getByRole("button", { name: /^1\.2\.0/ })).toHaveTextContent(/promoted/);
    expect(within(column("PROD")).getByRole("button", { name: /^1\.1\.0\b/ })).toHaveTextContent(/stable/i);
    expect(within(column("alpha-UAT")).queryAllByRole("button")).toHaveLength(0);
    expect(screen.getAllByRole("region").map((r) => r.getAttribute("aria-label"))).toEqual(["Unassigned", "DEV", "QA", "alpha-UAT", "PROD"]);
  });

  it("promotes the selected version with the New promotion dialog and shows the gates", async () => {
    const user = userEvent.setup();
    renderApp(BOARD);
    await board();
    await user.click(card("1.2.0"));
    const selected = screen.getByRole("region", { name: "Selected version" });
    expect(within(selected).getByText("In QA")).toBeInTheDocument();
    await user.click(within(selected).getByRole("button", { name: "Promote…" }));
    const dialog = await screen.findByRole("dialog", { name: "Promote arsenal-release 1.2.0" });
    const stage = within(dialog).getByRole("combobox", { name: "Target stage" });
    expect(stage).toHaveValue("alpha-UAT");
    expect(within(stage).queryByRole("option", { name: "QA" })).not.toBeInTheDocument();
    await user.click(within(dialog).getByRole("radio", { name: "Move" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Signing key (optional)" }), "release-gpg");
    await user.click(within(dialog).getByRole("tab", { name: "Target repositories" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Only these repositories" }), "alpha-uat-local{Enter}");
    await user.click(within(dialog).getByRole("checkbox", { name: "Overwrite existing files" }));
    await user.click(within(dialog).getByRole("button", { name: "Promote" }));
    expect(await within(dialog).findByText("Version 1.2.0 was promoted to alpha-UAT.")).toBeInTheDocument();
    expect(within(dialog).getByRole("region", { name: "Gates" })).toHaveTextContent("release-approved passed");
    expect(state.versionCalls).toEqual(["promote:arsenal-release/1.2.0:alpha-UAT:move:overwrite:key=release-gpg:include=alpha-uat-local"]);
    await user.click(within(dialog).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(within(column("alpha-UAT")).getByRole("button", { name: /^1\.2\.0/ })).toBeInTheDocument());
  });

  it("checks the form inline and keeps refusals and failed gates in the dialog", async () => {
    const user = userEvent.setup();
    state.promotionGateFails = "release-approved";
    renderApp(BOARD);
    await board();
    await user.click(card("1.2.0"));
    await user.click(screen.getByRole("button", { name: "Promote…" }));
    const dialog = await screen.findByRole("dialog");
    await user.selectOptions(within(dialog).getByRole("combobox", { name: "Target stage" }), "");
    await user.click(within(dialog).getByRole("tab", { name: "Target repositories" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Only these repositories" }), "r1{Enter}");
    await user.type(within(dialog).getByRole("textbox", { name: "Leave out these repositories" }), "r1{Enter}");
    expect(within(dialog).getByText("Included and left out at the same time: r1.")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Promote" }));
    // The stage problem is shown first, on its own tab.
    expect(await within(dialog).findByText("Choose the stage to promote to.")).toBeInTheDocument();
    await user.selectOptions(within(dialog).getByRole("combobox", { name: "Target stage" }), "PROD");
    await user.click(within(dialog).getByRole("tab", { name: "Target repositories" }));
    await user.click(within(within(dialog).getByRole("list", { name: "Leave out these repositories" })).getByRole("button", { name: "Remove r1" }));
    await user.click(within(dialog).getByRole("tab", { name: "Promotion stage" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Signing key (optional)" }), "nope");
    await user.click(within(dialog).getByRole("button", { name: "Promote" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Signing key nope was not found");
    await user.clear(within(dialog).getByRole("textbox", { name: "Signing key (optional)" }));
    await user.click(within(dialog).getByRole("button", { name: "Promote" }));
    expect(await within(dialog).findByText("The promotion to PROD failed.")).toBeInTheDocument();
    expect(within(dialog).getByRole("region", { name: "Gates" })).toHaveTextContent("release-approved failedNo approval was recorded");
    expect(within(dialog).getByText("Gate release-approved failed")).toBeInTheDocument();
  });

  it("rolls the selected version back and disables Promote for versions that are not completed", async () => {
    const user = userEvent.setup();
    renderApp(BOARD);
    await board();
    await user.click(card("1.1.0-rc.1"));
    expect(screen.getByRole("button", { name: "Promote…" })).toBeDisabled();
    expect(screen.getByText("Only a completed version can be promoted.")).toBeInTheDocument();
    await user.click(card("1.2.0"));
    await user.click(screen.getByRole("button", { name: "Roll back from QA…" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Roll back" }));
    expect(await screen.findByText("Version 1.2.0 was rolled back from QA.")).toBeInTheDocument();
    await waitFor(() => expect(within(column("DEV")).getByRole("button", { name: /^1\.2\.0/ })).toBeInTheDocument());
    await user.click(screen.getByRole("link", { name: "Open version" }));
    expect(await screen.findByRole("heading", { level: 1, name: "arsenal-release 1.2.0" })).toBeInTheDocument();
  });

  it("hides Promote and Roll back from non-admins", async () => {
    const user = userEvent.setup();
    state.isAdmin = false;
    renderApp(BOARD);
    await board();
    await user.click(card("1.2.0"));
    expect(screen.getByRole("link", { name: "Open version" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Promote…" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Roll back/ })).not.toBeInTheDocument();
  });

  it("shows loading, lifecycle errors with retry, a missing lifecycle, partial failures and the empty state", async () => {
    const user = userEvent.setup();
    state.brokenStages = ["lifecycle", "promotions:arsenal-release"];
    renderApp(BOARD);
    expect(await screen.findByRole("alert")).toHaveTextContent("Lifecycle unavailable");
    state.brokenStages = ["promotions:arsenal-release"];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    await board();
    expect(screen.getByText("When the versions were promoted could not be loaded.")).toBeInTheDocument();
    expect(within(column("QA")).getByRole("button", { name: /^1\.2\.0/ })).not.toHaveTextContent(/promoted/);
  });

  it("puts every version in Unassigned when the lifecycle has no stages, keeping stages it lacks", async () => {
    state.lifecycles = { "": [] };
    server.use(http.get("*/access/api/v2/lifecycle", () => HttpResponse.json({ errors: [{ status: 404, message: "none" }] }, { status: 404 })));
    renderApp("/release-bundles/arsenal-release?tab=stages&project=alpha");
    await board();
    expect(screen.getByText("No stages configured")).toBeInTheDocument();
    expect(screen.getAllByRole("region").map((r) => r.getAttribute("aria-label"))).toEqual(["Unassigned", "QA", "PROD"]);
    expect(within(column("QA")).getByText("Not in the lifecycle (any more)")).toBeInTheDocument();
  });

  it("shows the empty state for a bundle without versions", async () => {
    state.bundleVersions["arsenal-release"] = [];
    renderApp(BOARD);
    expect(await screen.findByText("No versions to place")).toBeInTheDocument();
  });

  it("offers Promote on the version page and follows the promotion", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles/platform/7.0.0");
    await screen.findByRole("tab", { name: "Timeline" });
    await user.click(screen.getByRole("button", { name: "Actions" }));
    await user.click(await screen.findByRole("menuitem", { name: "Promote…" }));
    const dialog = await screen.findByRole("dialog", { name: "Promote platform 7.0.0" });
    expect(within(dialog).getByText("The version is in DEV now.")).toBeInTheDocument();
    expect(within(dialog).getByRole("combobox", { name: "Target stage" })).toHaveValue("QA");
    await user.click(within(dialog).getByRole("button", { name: "Promote" }));
    expect(await within(dialog).findByText("Version 7.0.0 was promoted to QA.")).toBeInTheDocument();
    expect(state.versionCalls).toEqual(["promote:platform/7.0.0:QA:copy"]);
  });

  it("disables Promote on the version page while the version is not completed", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles/arsenal-release/1.1.0-rc.1?project=alpha");
    await screen.findByRole("tab", { name: "Timeline" });
    await user.click(screen.getByRole("button", { name: "Actions" }));
    expect(await screen.findByRole("menuitem", { name: "Promote (version not completed)" })).toHaveAttribute("aria-disabled", "true");
  });
});
