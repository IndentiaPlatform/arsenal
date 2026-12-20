import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { propertiesParam } from "../../api";
import { state } from "../../mocks/handlers";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";
import { keyProblem, parseValues, propertyRows } from "./propertyModel";

const JAR = "/artifacts/libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar";
const JAR_KEY = "libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar";
const details = () => screen.findByRole("region", { name: "Details" });

/** Tabs activate on focus (see details.test.tsx: jsdom clicks never reach a tab next to the file browser). */
async function openProperties(locale: "en" | "nl" = "en") {
  const name = locale === "en" ? "Properties" : "Eigenschappen";
  const el = await within(await details()).findByRole("tab", { name });
  el.focus();
  await waitFor(() => expect(el).toHaveAttribute("aria-selected", "true"));
  return within(await details()).findByRole("region", { name });
}

describe("properties model", () => {
  it("validates names and parses values", () => {
    expect(keyProblem(" ")).toBe("required");
    expect(keyProblem("a b")).toBe("invalid");
    expect(keyProblem("a=b")).toBe("invalid");
    expect(keyProblem("build.name")).toBeUndefined();
    expect(parseValues(" a, b ,, a,c ")).toEqual(["a", "b", "c"]);
    expect(propertyRows({ b: ["1"], a: ["2", "3"] })).toEqual([
      { key: "a", values: ["2", "3"] },
      { key: "b", values: ["1"] },
    ]);
  });

  it("escapes the properties matrix parameter", () => {
    expect(propertiesParam({ a: ["1", "2"], b: ["x=y;z|w\\v"] })).toBe(String.raw`a=1,2;b=x\=y\;z\|w\\v`);
  });
});

describe("properties tab", () => {
  it("lists the properties of a file", async () => {
    renderApp(JAR);
    const panel = await openProperties();
    expect(await within(panel).findByRole("cell", { name: "build.name" })).toBeInTheDocument();
    expect(within(panel).getByText("arsenal-backend")).toBeInTheDocument();
    expect(within(panel).getByText("approved")).toBeInTheDocument();
    expect(within(panel).getByText("smoke")).toBeInTheDocument();
  });

  it("says when an item has no properties", async () => {
    renderApp("/artifacts/libs-release-local/com/example-1.0.jar");
    const panel = await openProperties();
    expect(await within(panel).findByText("No properties are set on this item.")).toBeInTheDocument();
  });

  it("adds a property with several values, validating the form first", async () => {
    const user = userEvent.setup();
    renderApp(JAR);
    const panel = await openProperties();
    await within(panel).findByRole("cell", { name: "build.name" });
    await user.click(within(panel).getByRole("button", { name: "Add property" }));
    const dialog = await screen.findByRole("dialog", { name: "Add a property" });
    // A file has no recursive option.
    expect(within(dialog).queryByRole("switch")).not.toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(within(dialog).getByText("Enter a name.")).toBeInTheDocument();
    expect(within(dialog).getByText("Enter at least one value.")).toBeInTheDocument();
    await user.type(within(dialog).getByRole("textbox", { name: "Name" }), "bad name");
    expect(within(dialog).getByText(/A name cannot contain spaces/)).toBeInTheDocument();
    await user.clear(within(dialog).getByRole("textbox", { name: "Name" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Name" }), "release.channel");
    await user.type(within(dialog).getByRole("textbox", { name: "Values" }), "stable, lts{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(state.properties[JAR_KEY]["release.channel"]).toEqual(["stable", "lts"]);
    expect(await within(panel).findByRole("cell", { name: "release.channel" })).toBeInTheDocument();
    expect(within(panel).getByText("Property release.channel saved.")).toBeInTheDocument();
  });

  it("adds a property to a folder and everything under it", async () => {
    const user = userEvent.setup();
    renderApp("/artifacts/libs-release-local/com/?details=1");
    const panel = await openProperties();
    expect(await within(panel).findByRole("cell", { name: "owner" })).toBeInTheDocument();
    await user.click(within(panel).getByRole("button", { name: "Add property" }));
    const dialog = await screen.findByRole("dialog", { name: "Add a property" });
    await user.type(within(dialog).getByRole("textbox", { name: "Name" }), "retention");
    await user.type(within(dialog).getByRole("textbox", { name: "Values" }), "30d");
    await user.click(within(dialog).getByRole("switch", { name: "Also apply to everything under this folder" }));
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(state.properties["libs-release-local/com/example-1.0.jar"]?.retention).toEqual(["30d"]));
    expect(state.properties["libs-release-local/com"].retention).toEqual(["30d"]);
    expect(await within(panel).findByRole("cell", { name: "retention" })).toBeInTheDocument();
  });

  it("edits the values of a property", async () => {
    const user = userEvent.setup();
    renderApp(JAR);
    const panel = await openProperties();
    await user.click(await within(panel).findByRole("button", { name: "Edit qa.status" }));
    const dialog = await screen.findByRole("dialog", { name: "Edit property qa.status" });
    const values = within(dialog).getByRole("textbox", { name: "Values" });
    expect(values).toHaveValue("approved, smoke");
    await user.clear(values);
    await user.type(values, "rejected");
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await within(panel).findByText("rejected")).toBeInTheDocument();
    expect(within(panel).queryByText("approved")).not.toBeInTheDocument();
    expect(state.properties[JAR_KEY]["qa.status"]).toEqual(["rejected"]);
  });

  it("deletes a property after confirmation", async () => {
    const user = userEvent.setup();
    renderApp(JAR);
    const panel = await openProperties();
    await user.click(await within(panel).findByRole("button", { name: "Delete build.number" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Delete property build.number?" });
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(within(panel).queryByRole("cell", { name: "build.number" })).not.toBeInTheDocument());
    expect(state.properties[JAR_KEY]["build.number"]).toBeUndefined();
    expect(within(panel).getByText("Property build.number deleted.")).toBeInTheDocument();
  });

  it("keeps a dialog open with the server's error", async () => {
    server.use(
      http.delete("*/artifactory/api/storage/*", () =>
        HttpResponse.json({ errors: [{ status: 403, message: "Not allowed to annotate" }] }, { status: 403 }),
      ),
      http.put("*/artifactory/api/storage/*", () =>
        HttpResponse.json({ errors: [{ status: 403, message: "Not allowed to annotate" }] }, { status: 403 }),
      ),
    );
    const user = userEvent.setup();
    state.isAdmin = false;
    renderApp(JAR);
    const panel = await openProperties();
    await user.click(await within(panel).findByRole("button", { name: "Delete build.number" }));
    const confirm = await screen.findByRole("alertdialog");
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    expect(await within(confirm).findByText("Not allowed to annotate")).toBeInTheDocument();
    await user.click(within(confirm).getByRole("button", { name: "Cancel" }));

    await user.click(within(panel).getByRole("button", { name: "Add property" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByRole("textbox", { name: "Name" }), "a");
    await user.type(within(dialog).getByRole("textbox", { name: "Values" }), "b{Enter}");
    expect(await within(dialog).findByText("Not allowed to annotate")).toBeInTheDocument();
    expect(state.properties[JAR_KEY].a).toBeUndefined();
  });

  it("shows load errors with retry", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/storage/*", ({ request }) =>
        fail && new URL(request.url).searchParams.has("properties")
          ? HttpResponse.json({ errors: [{ status: 500, message: "props down" }] }, { status: 500 })
          : undefined,
      ),
    );
    const user = userEvent.setup();
    renderApp(JAR);
    const panel = await openProperties();
    expect(await within(panel).findByText("props down")).toBeInTheDocument();
    expect(within(panel).getByRole("button", { name: "Add property" })).toBeDisabled();
    fail = false;
    await user.click(within(panel).getByRole("button", { name: "Retry" }));
    expect(await within(panel).findByRole("cell", { name: "build.name" })).toBeInTheDocument();
  });

  it("has no Properties tab for a remote item that is not cached", async () => {
    renderApp("/artifacts/npm-remote/lodash/lodash-4.17.20.tgz");
    const pane = await details();
    expect(await within(pane).findByText("Not cached yet. The first download fetches it from the upstream.")).toBeInTheDocument();
    expect(within(pane).queryByRole("tab", { name: "Properties" })).not.toBeInTheDocument();
  });

  it("renders Dutch labels", async () => {
    renderApp(JAR, "nl");
    const panel = await openProperties("nl");
    expect(await within(panel).findByRole("button", { name: "Eigenschap toevoegen" })).toBeInTheDocument();
  });
});
