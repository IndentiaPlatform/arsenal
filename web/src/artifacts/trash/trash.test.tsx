import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../../mocks/handlers";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";
import { createTrashAdapter } from "../adapter";
import { originalLocation, restoreTarget, trashFacts } from "./model";

const OLD = "libs-release-local/old/old-0.9.jar";
const NOTES = "libs-release-local/old/notes.txt";
const details = () => screen.findByRole("region", { name: "Details" });
const sources = async () =>
  within(await screen.findByRole("region", { name: "Repository browser" })).getByRole("navigation", { name: "Repositories" });
const deletedItems = async () => within(await details()).findByRole("region", { name: "Deleted items" });

describe("trash can model", () => {
  it("reads the original place, time and user from the trash properties", () => {
    const facts = trashFacts(OLD, {
      "trash.time": ["1762776000000"],
      "trash.deletedBy": ["dev"],
      "trash.originalRepository": ["libs-release-local"],
      "trash.originalPath": ["/old/old-0.9.jar"],
    });
    expect(facts).toEqual({ repo: "libs-release-local", path: "old/old-0.9.jar", deletedAt: new Date(1762776000000), deletedBy: "dev" });
    expect(originalLocation(facts)).toBe(OLD);
  });

  it("falls back to the trash layout when the properties are missing", () => {
    expect(trashFacts(NOTES)).toEqual({ repo: "libs-release-local", path: "old/notes.txt", deletedAt: undefined, deletedBy: undefined });
    expect(originalLocation(trashFacts("libs-release-local"))).toBe("libs-release-local");
    expect(trashFacts("a/b", { "trash.time": ["2026-11-10T12:00:00Z"] }).deletedAt).toEqual(new Date("2026-11-10T12:00:00Z"));
    expect(trashFacts("a/b", { "trash.time": ["soon"] }).deletedAt).toBeUndefined();
  });

  it("checks a restore target", () => {
    expect(restoreTarget("libs", " a/ b.jar ")).toEqual({ to: "libs/a/b.jar" });
    expect(restoreTarget("", "a")).toEqual({ problem: "repo" });
    expect(restoreTarget("libs", " / ")).toEqual({ problem: "required" });
    expect(restoreTarget("libs", "a/../b")).toEqual({ problem: "invalid" });
  });

  it("lists the trash can through the storage API", async () => {
    const adapter = createTrashAdapter("Trash can");
    expect(adapter.label).toBe("Trash can");
    expect(adapter.capabilities.download).toBeFalsy();
    expect((await adapter.list("/libs-release-local/old/")).nodes.map((n) => n.path)).toEqual([
      "/libs-release-local/old/old-0.9.jar",
      "/libs-release-local/old/notes.txt",
    ]);
  });
});

describe("trash can", () => {
  it("is the last source of the browser and lists deleted items with their original place and date", async () => {
    renderApp("/artifacts/auto-trashcan/libs-release-local/old/");
    const buttons = within(await sources()).getAllByRole("button");
    expect(buttons[buttons.length - 1]).toHaveAccessibleName("Trash can");
    expect(buttons[buttons.length - 1]).toHaveAttribute("aria-current", "page");

    const table = await deletedItems();
    const rows = await within(table).findAllByRole("row");
    expect(rows).toHaveLength(3);
    expect(within(rows[1]).getByText(OLD)).toBeInTheDocument();
    await waitFor(() => expect(within(rows[1]).getByText(new Date(Date.parse("2026-11-10T12:00:00Z")).toLocaleString("en-GB"))).toBeInTheDocument());
    expect(within(rows[2]).getByText(NOTES)).toBeInTheDocument();
    expect(within(rows[2]).getByText("—")).toBeInTheDocument();
  });

  it("shows a deleted file with who deleted it", async () => {
    renderApp(`/artifacts/auto-trashcan/${OLD}`);
    const pane = await details();
    expect(await within(pane).findByText("dev")).toBeInTheDocument();
    expect(within(pane).getByText("Deleted by")).toBeInTheDocument();
    expect(within(pane).getByRole("toolbar", { name: "Actions for old-0.9.jar" })).toBeInTheDocument();
  });

  it("restores an item to its original place", async () => {
    const user = userEvent.setup();
    renderApp("/artifacts/auto-trashcan/libs-release-local/old/");
    await user.click(await within(await deletedItems()).findByRole("button", { name: "Restore old-0.9.jar…" }));
    const dialog = await screen.findByRole("dialog", { name: "Restore old-0.9.jar" });
    expect(within(dialog).getByRole("radio", { name: /Original location/ })).toBeChecked();
    await user.click(within(dialog).getByRole("button", { name: "Restore" }));
    expect(await screen.findByText(`Restored ${OLD} to ${OLD}.`)).toBeInTheDocument();
    expect(state.storage[OLD]).toBeDefined();
    expect(state.storage[`auto-trashcan/${OLD}`]).toBeUndefined();
    expect(state.properties[OLD]?.["trash.time"]).toBeUndefined();
    await waitFor(async () => expect(within(await deletedItems()).queryByText(OLD)).not.toBeInTheDocument());
  });

  it("restores to another repository and path, checking the path first", async () => {
    const user = userEvent.setup();
    renderApp("/artifacts/auto-trashcan/libs-release-local/old/");
    await user.click(await within(await deletedItems()).findByRole("button", { name: "Restore notes.txt…" }));
    const dialog = await screen.findByRole("dialog", { name: "Restore notes.txt" });
    await user.click(within(dialog).getByRole("radio", { name: "Another location" }));
    await user.selectOptions(await within(dialog).findByRole("combobox", { name: "Target repository" }), "libs-federated");
    const path = within(dialog).getByRole("textbox", { name: "Target path" });
    expect(path).toHaveValue("old/notes.txt");
    await user.clear(path);
    await user.click(within(dialog).getByRole("button", { name: "Restore" }));
    expect(within(dialog).getByText("Enter a target path.")).toBeInTheDocument();
    expect(path).toHaveAttribute("aria-invalid", "true");
    await user.type(path, "docs/notes.txt");
    await user.click(within(dialog).getByRole("button", { name: "Restore" }));
    expect(await screen.findByText(`Restored ${NOTES} to libs-federated/docs/notes.txt.`)).toBeInTheDocument();
    expect(state.storage["libs-federated/docs/notes.txt"]).toBeDefined();
  });

  it("shows a refused restore inside the dialog", async () => {
    server.use(
      http.post("*/artifactory/api/trash/restore/*", () =>
        HttpResponse.json({ errors: [{ status: 403, message: "Not allowed to deploy to libs-release-local" }] }, { status: 403 }),
      ),
    );
    const user = userEvent.setup();
    renderApp("/artifacts/auto-trashcan/libs-release-local/old/");
    await user.click(await within(await deletedItems()).findByRole("button", { name: "Restore old-0.9.jar…" }));
    const dialog = await screen.findByRole("dialog", { name: "Restore old-0.9.jar" });
    await user.click(within(dialog).getByRole("button", { name: "Restore" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Not allowed to deploy to libs-release-local");
  });

  it("deletes the item shown permanently and opens its folder", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(`/artifacts/auto-trashcan/${OLD}`);
    const bar = await within(await details()).findByRole("toolbar", { name: "Actions for old-0.9.jar" });
    await user.click(within(bar).getByRole("button", { name: "Delete permanently…" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Delete old-0.9.jar permanently?" });
    expect(confirm).toHaveTextContent(`${OLD} is removed from the trash can for good.`);
    await user.click(within(confirm).getByRole("button", { name: "Delete permanently" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/auto-trashcan/libs-release-local/old/"));
    expect(await screen.findByText(`Deleted ${OLD} permanently.`)).toBeInTheDocument();
    expect(state.storage[`auto-trashcan/${OLD}`]).toBeUndefined();
  });

  it("lets an admin empty the trash can", async () => {
    const user = userEvent.setup();
    renderApp("/artifacts/auto-trashcan/");
    await user.click(await within(await details()).findByRole("button", { name: "Empty trash can…" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Empty the trash can?" });
    await user.click(within(confirm).getByRole("button", { name: "Empty trash can" }));
    expect(await screen.findByText("The trash can was emptied.")).toBeInTheDocument();
    expect(await within(await details()).findByText("The trash can is empty")).toBeInTheDocument();
  });

  it("shows a refused empty inside the confirmation", async () => {
    server.use(
      http.post("*/artifactory/api/trash/empty", () => HttpResponse.json({ errors: [{ status: 500, message: "Storage is busy" }] }, { status: 500 })),
    );
    const user = userEvent.setup();
    renderApp("/artifacts/auto-trashcan/");
    await user.click(await within(await details()).findByRole("button", { name: "Empty trash can…" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Empty the trash can?" });
    await user.click(within(confirm).getByRole("button", { name: "Empty trash can" }));
    expect(await within(confirm).findByRole("alert")).toHaveTextContent("Storage is busy");
  });

  it("hides Empty trash can from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/artifacts/auto-trashcan/");
    expect(await within(await deletedItems()).findAllByText("libs-release-local")).toHaveLength(2);
    expect(within(await details()).queryByRole("button", { name: "Empty trash can…" })).not.toBeInTheDocument();
  });

  it("is not a source when the trash can is off", async () => {
    state.trashEnabled = false;
    renderApp("/artifacts/libs-release-local/");
    const nav = await sources();
    expect(within(nav).getByRole("button", { name: "libs-release-local" })).toBeInTheDocument();
    expect(within(nav).queryByRole("button", { name: "Trash can" })).not.toBeInTheDocument();
  });

  it("says so when the trash can is opened while it is off", async () => {
    state.trashEnabled = false;
    renderApp("/artifacts/auto-trashcan/");
    expect(await screen.findByRole("alert")).toHaveTextContent("The trash can is not enabled on this server.");
  });

  it("shows an error with a retry when a trash folder cannot be listed", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/storage/auto-trashcan/libs-release-local/old", ({ request }) =>
        fail && !new URL(request.url).search ? HttpResponse.json({ errors: [{ status: 500, message: "Listing failed" }] }, { status: 500 }) : undefined,
      ),
    );
    const user = userEvent.setup();
    renderApp("/artifacts/auto-trashcan/libs-release-local/old/");
    const pane = await details();
    expect(await within(pane).findByText("Listing failed")).toBeInTheDocument();
    fail = false;
    await user.click(within(pane).getByRole("button", { name: "Retry" }));
    expect(await within(await deletedItems()).findByText(OLD)).toBeInTheDocument();
  });

  it("moves an item deleted from a local repository to the trash can", async () => {
    const res = await fetch("http://localhost/artifactory/libs-release-local/com/example-1.0.jar", { method: "DELETE" });
    expect(res.status).toBe(204);
    expect(state.storage["auto-trashcan/libs-release-local/com/example-1.0.jar"]).toBeDefined();
    expect(state.properties["auto-trashcan/libs-release-local/com/example-1.0.jar"]?.["trash.originalPath"]).toEqual(["com/example-1.0.jar"]);
  });

  it("speaks Dutch", async () => {
    renderApp("/artifacts/auto-trashcan/libs-release-local/old/", "nl");
    expect(await screen.findByRole("button", { name: "Prullenbak" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "old-0.9.jar terugzetten…" })).toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: "Oorspronkelijke locatie" })).toBeInTheDocument();
  });
});
