import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  baseOf,
  connectedDeployments,
  formatLag,
  isCurrentMember,
  isMemberSite,
  memberKey,
  memberUrlFor,
  memberUrlProblem,
  mirrorState,
} from "./federationModel";

const BASE = "https://arsenal.example.test";
const EU = "https://arsenal-eu.example.test/artifactory/libs-federated";
const OWN = `${BASE}/artifactory/libs-federated`;
const fed = () => state.repos.find((r) => r.key === "libs-federated");
const card = (url: RegExp | string) => screen.findByRole("group", { name: new RegExp(typeof url === "string" ? url.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&") : url.source) });

describe("federation model", () => {
  it("splits member URLs and finds this site's member", () => {
    expect(memberUrlFor(`${BASE}/`, " r ")).toBe(`${BASE}/artifactory/r`);
    expect(baseOf(EU)).toBe("https://arsenal-eu.example.test");
    expect(memberKey(EU)).toBe("libs-federated");
    expect(memberKey("https://x.test/other")).toBe("");
    expect(isCurrentMember(OWN, BASE)).toBe(true);
    expect(isCurrentMember(OWN.toUpperCase().replace("HTTPS", "https"), BASE)).toBe(true);
    expect(isCurrentMember(EU, BASE)).toBe(false);
  });

  it("checks a new member URL", () => {
    const members = [{ url: EU }];
    expect(memberUrlProblem("", members)).toBe("required");
    expect(memberUrlProblem("ftp://x.test/artifactory/a", members)).toBe("url");
    expect(memberUrlProblem("https://x.test/a", members)).toBe("path");
    expect(memberUrlProblem("https://x.test/artifactory/a/b", members)).toBe("path");
    expect(memberUrlProblem(`${EU}/`, members)).toBe("duplicate");
    expect(memberUrlProblem("https://x.test/artifactory/a", members)).toBeUndefined();
  });

  it("lists connected deployments and knows member sites", () => {
    const configs = [{ members: [{ url: OWN }, { url: EU }] }, { members: [{ url: "https://b.test/artifactory/x" }, { url: `${EU}2` }] }];
    expect(connectedDeployments(configs, BASE)).toEqual(["https://arsenal-eu.example.test", "https://b.test"]);
    expect(isMemberSite({}, BASE)).toBe(false);
    expect(isMemberSite({ federationOwner: `${BASE}/` }, BASE)).toBe(false);
    expect(isMemberSite({ federationOwner: "https://b.test" }, BASE)).toBe(true);
  });

  it("folds mirror states and formats the lag", () => {
    expect(mirrorState("IN_SYNC")).toBe("healthy");
    expect(mirrorState("lagging")).toBe("lagging");
    expect(mirrorState("ERROR")).toBe("failing");
    expect(mirrorState("PAUSED")).toBe("paused");
    expect(mirrorState("WHAT")).toBe("unknown");
    expect(formatLag(undefined, "en")).toBe("—");
    expect(formatLag(4000, "en")).toBe("4 sec");
    expect(formatLag(180_000, "en")).toBe("3 min");
    expect(formatLag(7_200_000, "en")).toBe("2 hr");
  });
});

describe("federated repository editor", () => {
  it("opens on the Federation tab with a card per member", async () => {
    renderApp("/admin/repositories/federated/libs-federated/edit");
    expect(await screen.findByRole("tab", { name: "Federation" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["Basic", "Federation", "Advanced"]);
    const own = await card(OWN);
    expect(within(own).getByText("Current")).toBeInTheDocument();
    expect(within(own).queryByRole("switch")).not.toBeInTheDocument();
    expect(within(own).queryByRole("button", { name: /Remove/ })).not.toBeInTheDocument();
    const eu = await card(EU);
    expect(within(eu).getByText("Paused")).toBeInTheDocument();
    expect(within(eu).getByRole("switch", { name: "Sync" })).not.toBeChecked();
  });

  it("resumes a member and marks it receiving only, saved with Save", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/federated/libs-federated/edit");
    const eu = await card(EU);
    await user.click(within(eu).getByRole("switch", { name: "Sync" }));
    await user.click(within(eu).getByRole("checkbox", { name: "Receiving only" }));
    expect(within(eu).getByText("Syncing")).toBeInTheDocument();
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Push configuration" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Changes to libs-federated saved.")).toBeInTheDocument();
    expect(fed()?.members?.find((m) => m.url === EU)).toEqual({ url: EU, enabled: true, receivingOnly: true });
  });

  it("adds a member by URL with validation, then saves it", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/federated/libs-federated/edit");
    await user.click(await screen.findByRole("button", { name: "Add repository" }));
    const dialog = await screen.findByRole("dialog", { name: "Add a member repository" });
    await user.click(within(dialog).getByRole("radio", { name: "Member URL" }));
    const input = within(dialog).getByRole("textbox", { name: "Repository URL" });
    await user.click(within(dialog).getByRole("button", { name: "Add" }));
    expect(within(dialog).getByText("Enter the member's repository URL.")).toBeInTheDocument();
    await user.type(input, "https://us.example.test/libs");
    expect(within(dialog).getByText("The URL must end in /artifactory/<repository key>.")).toBeInTheDocument();
    await user.clear(input);
    await user.type(input, EU);
    expect(within(dialog).getByText("This repository is already a member.")).toBeInTheDocument();
    await user.clear(input);
    await user.type(input, "https://us.example.test/artifactory/libs-federated{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());

    const added = await card("https://us.example.test/artifactory/libs-federated");
    expect(within(added).getByText("Not saved")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Changes to libs-federated saved.")).toBeInTheDocument();
    expect(fed()?.members?.map((m) => m.url)).toContain("https://us.example.test/artifactory/libs-federated");
  });

  it("adds a member from a connected deployment and drops an unsaved one again", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/federated/libs-federated/edit");
    await user.click(await screen.findByRole("button", { name: "Add repository" }));
    const dialog = await screen.findByRole("dialog", { name: "Add a member repository" });
    expect(within(dialog).getByRole("radio", { name: "Connected deployment" })).toBeChecked();
    expect(within(dialog).getByRole("combobox", { name: "Deployment" })).toHaveValue("https://arsenal-eu.example.test");
    // The default key is this repository's, which is already a member there.
    expect(within(dialog).getByText("This repository is already a member.")).toBeInTheDocument();
    const key = within(dialog).getByRole("textbox", { name: "Repository key" });
    await user.clear(key);
    await user.type(key, "libs-mirror");
    expect(within(dialog).getByText("https://arsenal-eu.example.test/artifactory/libs-mirror")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Add" }));

    const added = await card("https://arsenal-eu.example.test/artifactory/libs-mirror");
    await user.click(within(added).getByRole("button", { name: /Remove/ }));
    await waitFor(() => expect(screen.queryByRole("group", { name: /libs-mirror/ })).not.toBeInTheDocument());
    expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument();
  });

  it("removes a saved member through the server after confirming", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/federated/libs-federated/edit");
    await user.click(within(await card(EU)).getByRole("button", { name: `Remove ${EU}` }));
    const confirm = await screen.findByRole("alertdialog", { name: "Remove this member?" });
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));
    expect(await screen.findByText(`${EU} removed.`)).toBeInTheDocument();
    expect(fed()?.members?.map((m) => m.url)).toEqual([OWN]);
    expect(screen.queryByRole("group", { name: /arsenal-eu/ })).not.toBeInTheDocument();
    expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument();
  });

  it("shows why removing failed", async () => {
    server.use(http.post("*/artifactory/api/federation/removeMember", () => HttpResponse.json({ errors: [{ status: 409, message: "Member busy" }] }, { status: 409 })));
    const user = userEvent.setup();
    renderApp("/admin/repositories/federated/libs-federated/edit");
    await user.click(within(await card(EU)).getByRole("button", { name: `Remove ${EU}` }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Remove" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Member busy");
    expect(fed()?.members).toHaveLength(2);
  });

  it("pushes the configuration to the members", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/federated/libs-federated/edit");
    await user.click(await screen.findByRole("button", { name: "Push configuration" }));
    expect(await screen.findByText("Configuration of libs-federated pushed to its members.")).toBeInTheDocument();
    expect(state.federationCalls).toEqual(["configSync:libs-federated"]);
  });

  it("shows the federation status and starts full and forced syncs", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/federated/libs-federated/edit");
    await user.click(await screen.findByRole("button", { name: "Federation status" }));
    const dialog = await screen.findByRole("dialog", { name: "Federation status of libs-federated" });
    expect(await within(dialog).findByText("1,250")).toBeInTheDocument();
    expect(within(dialog).getByText("Metadata only")).toBeInTheDocument();
    const row = within(dialog).getByText(EU).closest("tr") as HTMLElement;
    expect(within(row).getByText("Paused")).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Full sync" }));
    expect(await within(dialog).findByText("Full sync of libs-federated started.")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Force full sync" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Force a full sync of libs-federated?" });
    await user.click(within(confirm).getByRole("button", { name: "Force full sync" }));
    expect(await screen.findByText("Forced full sync of libs-federated started.")).toBeInTheDocument();
    expect(state.federationCalls).toEqual(["fullSync:libs-federated", "forceFullSync:libs-federated"]);
  });

  it("shows error with retry and empty states of the status", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/v2/federation/status/repo/:key", () =>
        fail ? HttpResponse.json({ errors: [{ status: 503, message: "Federation service down" }] }, { status: 503 }) : HttpResponse.json({ repoKey: "libs-federated", mirrors: [] }),
      ),
    );
    const user = userEvent.setup();
    renderApp("/admin/repositories/federated/libs-federated/edit");
    await user.click(await screen.findByRole("button", { name: "Federation status" }));
    const dialog = await screen.findByRole("dialog");
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Federation service down");
    fail = false;
    await user.click(within(dialog).getByRole("button", { name: "Retry" }));
    expect(await within(dialog).findByText("No mirrors report a status yet.")).toBeInTheDocument();
  });

  it("converts a federated repository to a local one", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/repositories/federated/libs-federated/edit");
    await user.click(await screen.findByRole("button", { name: "Convert to local repository" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Convert to local repository" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/repositories/local/libs-federated/edit"));
    expect(await screen.findByText("Repository libs-federated is now a local repository.")).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Multi-site" })).toHaveAttribute("aria-selected", "true");
    expect(fed()?.rclass).toBe("local");
  });

  it("shows the members read-only on a member site", async () => {
    fed()!.federationOwner = "https://arsenal-eu.example.test";
    renderApp("/admin/repositories/federated/libs-federated/edit");
    expect(await screen.findByText("This site is a member")).toBeInTheDocument();
    await card(EU);
    expect(screen.queryByRole("button", { name: "Add repository" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Push configuration" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Convert to local repository" })).not.toBeInTheDocument();
    expect(screen.queryByRole("switch", { name: "Sync" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Federation status" })).toBeInTheDocument();
  });

  it("says when there are no members", async () => {
    fed()!.members = [];
    renderApp("/admin/repositories/federated/libs-federated/edit");
    expect(await screen.findByText("No members yet")).toBeInTheDocument();
  });

  it("creates a federated repository with this site as its first member", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/repositories/new/federated");
    expect(await screen.findByRole("heading", { name: "New federated repository" })).toBeInTheDocument();
    await user.click(screen.getByRole("radio", { name: "Generic" }));
    await user.click(screen.getByRole("button", { name: /Continue/ }));
    await user.type(await screen.findByRole("textbox", { name: "Repository key" }), "shared-fed");
    expect(await screen.findByText("The key is free.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Continue/ }));
    await user.click(await screen.findByRole("button", { name: /Create/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/repositories/federated/shared-fed/edit"));
    expect(await card(`${BASE}/artifactory/shared-fed`)).toBeInTheDocument();
    expect(state.repos.find((r) => r.key === "shared-fed")?.members).toEqual([{ url: `${BASE}/artifactory/shared-fed`, enabled: true }]);
  });
});

describe("local repository Multi-site tab", () => {
  it("converts a local repository to a federated one", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/repositories/local/pypi-local/edit?tab=multi-site");
    expect(await screen.findByRole("radio", { name: "Federation" })).toBeChecked();
    await user.click(screen.getByRole("button", { name: "Convert to federated repository" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Convert to federated repository" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/repositories/federated/pypi-local/edit"));
    expect(await screen.findByText("Repository pypi-local is now federated. Add the other members here.")).toBeInTheDocument();
    expect(await card(`${BASE}/artifactory/pypi-local`)).toBeInTheDocument();
    expect(state.repos.find((r) => r.key === "pypi-local")?.rclass).toBe("federated");
  });

  it("shows the server's reason when converting fails", async () => {
    server.use(http.post("*/artifactory/api/federation/migrate/:key", () => HttpResponse.json({ errors: [{ status: 400, message: "Federation service is off" }] }, { status: 400 })));
    const user = userEvent.setup();
    renderApp("/admin/repositories/local/pypi-local/edit?tab=multi-site");
    await user.click(await screen.findByRole("button", { name: "Convert to federated repository" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Convert to federated repository" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Federation service is off");
  });

  it("opens in Replication mode when replications exist and links to them", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/repositories/local/libs-release-local/edit?tab=multi-site");
    expect(await screen.findByRole("radio", { name: "Replication" })).toBeChecked();
    expect(screen.getByText("1 replication target(s) are set up for this repository.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Open the Replications tab" }));
    expect(router.state.location.search).toBe("?tab=replications");
    await user.click(screen.getByRole("tab", { name: "Multi-site" }));
    await user.click(await screen.findByRole("radio", { name: "Federation" }));
    expect(screen.getByRole("button", { name: "Convert to federated repository" })).toBeInTheDocument();
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp("/admin/repositories/federated/libs-federated/edit");
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
  });
});
