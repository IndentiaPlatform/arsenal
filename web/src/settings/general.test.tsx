import { screen, waitFor, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  dateFormatProblem,
  formatDate,
  generalChanges,
  generalDraft,
  generalProblems,
  generalValues,
  GENERAL_DEFAULTS,
  logoProblem,
  readGeneral,
} from "./generalModel";

const PATH = "/admin/settings/general";

async function fill(user: UserEvent, el: HTMLElement, text: string) {
  await user.clear(el);
  if (text) {
    await user.click(el);
    await user.paste(text);
  }
}
const form = async () => screen.findByRole("form", { name: "General settings" });
const saveButton = () => screen.getByRole("button", { name: "Save" });

describe("general settings model", () => {
  it("reads the settings of a descriptor and falls back to defaults", () => {
    const xml = `<config xmlns="urn:x"><urlBase>https://a.test</urlBase><serverName>s1</serverName><offlineMode>true</offlineMode>
      <folderDownloadConfig><enabled>true</enabled><maxFiles>12</maxFiles></folderDownloadConfig>
      <trashcanConfig><enabled>false</enabled><retentionPeriodDays>3</retentionPeriodDays></trashcanConfig>
      <replicationsConfig><blockPullReplications>true</blockPullReplications></replicationsConfig></config>`;
    const g = readGeneral(xml)!;
    expect(g.urlBase).toBe("https://a.test");
    expect(g.serverName).toBe("s1");
    expect(g.offlineMode).toBe(true);
    expect(g.dateFormat).toBe(GENERAL_DEFAULTS.dateFormat);
    expect(g.folderDownload).toEqual({ ...GENERAL_DEFAULTS.folderDownload, enabled: true, maxFiles: 12 });
    expect(g.trashcan).toEqual({ enabled: false, allowPermDeletes: false, retentionPeriodDays: 3 });
    expect(g.replications).toEqual({ blockPushReplications: false, blockPullReplications: true });
    expect(readGeneral("<nope/>")).toBeUndefined();
    expect(readGeneral("")).toBeUndefined();
  });

  it("checks fields, skipping switched-off sections", () => {
    const d = generalDraft(GENERAL_DEFAULTS);
    expect(generalProblems(d)).toEqual({});
    expect(generalProblems({ ...d, urlBase: "ftp://x", dateFormat: "", fileUploadMaxSizeMb: "x" })).toEqual({
      urlBase: "url",
      dateFormat: "required",
      fileUploadMaxSizeMb: "number",
    });
    // Folder download is off by default: its numbers are not checked.
    expect(generalProblems({ ...d, folderDownload: { ...d.folderDownload, maxFiles: "0" } })).toEqual({});
    expect(generalProblems({ ...d, folderDownload: { ...d.folderDownload, enabled: true, maxFiles: "0" } })).toEqual({ maxFiles: "range" });
    expect(generalProblems({ ...d, systemMessage: { ...d.systemMessage, enabled: true, titleColor: "red" } })).toEqual({
      messageTitle: "required",
      titleColor: "color",
    });
    expect(generalProblems({ ...d, loginMessage: { enabled: true, message: " " } })).toEqual({ loginMessage: "required" });
    expect(logoProblem("data:image/png;base64,AAAA")).toBeUndefined();
    expect(logoProblem("javascript:alert(1)")).toBe("url");
  });

  it("writes a date with a pattern", () => {
    const d = new Date(2026, 0, 5, 14, 7, 9);
    expect(formatDate("dd-MM-yyyy HH:mm:ss", d, "en")).toBe("05-01-2026 14:07:09");
    expect(formatDate("d MMM yy 'at' h a", d, "en")).toBe("5 Jan 26 at 2 PM");
    expect(dateFormatProblem("dd-MM-yy Q")).toBe("dateFormat");
    expect(dateFormatProblem("dd 'open")).toBe("dateFormat");
    expect(formatDate("dd-MM-yy Q", d, "en")).toBeUndefined();
  });

  it("sends the base URL apart and only the changed values in the patch", () => {
    const stored = GENERAL_DEFAULTS;
    const d = generalDraft(stored);
    expect(generalChanges(stored, generalValues(d))).toEqual({ urlBase: undefined, patch: undefined });
    const next = generalValues({ ...d, urlBase: "https://lb.test/", serverName: " s2 ", trashcan: { ...d.trashcan, retentionPeriodDays: "30" } });
    expect(generalChanges(stored, next)).toEqual({
      urlBase: "https://lb.test",
      patch: { serverName: "s2", trashcanConfig: { retentionPeriodDays: 30 } },
    });
  });
});

describe("general settings page", () => {
  it("shows the stored settings", async () => {
    renderApp(PATH);
    expect(await screen.findByRole("heading", { level: 1, name: "General settings" })).toBeInTheDocument();
    expect(await screen.findByLabelText("Custom base URL")).toHaveValue("https://arsenal.example.test");
    expect(screen.getByLabelText("Server name")).toHaveValue("arsenal-eu-1");
    expect(screen.getByLabelText("Keep items for (days)")).toHaveValue("14");
    expect(screen.getByRole("switch", { name: "Use the trash can" })).toBeChecked();
    expect(screen.getByText(/^Example: /)).toBeInTheDocument();
    expect(screen.getByText("No custom logo: the default one is shown.")).toBeInTheDocument();
    // Nothing changed: nothing to save.
    expect(saveButton()).toBeDisabled();
  });

  it("saves the base URL with its own call and the rest as one patch", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await fill(user, await screen.findByLabelText("Custom base URL"), "https://lb.example.test");
    await fill(user, screen.getByLabelText("Server name"), "arsenal-eu-2");
    await user.click(screen.getByRole("switch", { name: "Offline mode" }));
    await user.click(screen.getByRole("switch", { name: "Block push replication" }));
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
    await user.click(saveButton());
    expect(await screen.findByText("General settings saved.")).toBeInTheDocument();
    expect(state.baseUrlCalls).toEqual(["https://lb.example.test"]);
    expect(state.configPatches).toEqual([{ serverName: "arsenal-eu-2", offlineMode: true, replicationsConfig: { blockPushReplications: true } }]);
    expect(state.urlBase).toBe("https://lb.example.test");
    expect(state.replicationBlock.blockPushReplications).toBe(true);
    // The form starts again from what the server keeps.
    await waitFor(() => expect(screen.getByLabelText("Server name")).toHaveValue("arsenal-eu-2"));
    expect(saveButton()).toBeDisabled();
  });

  it("does not call the base URL endpoint when only other values change", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await user.click(await screen.findByRole("switch", { name: "Use the trash can" }));
    expect(screen.getByLabelText("Keep items for (days)")).toBeDisabled();
    await user.click(saveButton());
    expect(await screen.findByText("General settings saved.")).toBeInTheDocument();
    expect(state.baseUrlCalls).toEqual([]);
    expect(state.configPatches).toEqual([{ trashcanConfig: { enabled: false } }]);
    expect(state.trashEnabled).toBe(false);
  });

  it("checks fields inline and does not save while one is wrong", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await fill(user, await screen.findByLabelText("Custom base URL"), "lb.example.test");
    expect(screen.getByLabelText("Custom base URL")).toHaveAccessibleDescription("Enter an address that starts with http:// or https://.");
    await fill(user, screen.getByLabelText("Maximum number of files"), "0");
    expect(screen.getByLabelText("Maximum number of files")).toHaveAttribute("aria-invalid", "true");
    expect(screen.getByText("Enter a value from 1 to 1000000.")).toBeInTheDocument();
    await fill(user, screen.getByLabelText("Date format"), "dd-MM-yy Q");
    expect(screen.getByText("No example: the pattern is not valid.")).toBeInTheDocument();
    await user.click(saveButton());
    expect(screen.getByText("3 fields need attention before saving.")).toBeInTheDocument();
    expect(state.baseUrlCalls).toEqual([]);
    expect(state.configPatches).toEqual([]);
  });

  it("discards changes", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await fill(user, await screen.findByLabelText("Server name"), "other");
    await user.click(screen.getByRole("button", { name: "Discard changes" }));
    expect(screen.getByLabelText("Server name")).toHaveValue("arsenal-eu-1");
    expect(saveButton()).toBeDisabled();
  });

  it("edits the banner and the sign-in message", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await user.click(await screen.findByRole("switch", { name: "Show a banner" }));
    expect(screen.getByText("This field is required.")).toBeInTheDocument();
    await fill(user, screen.getByLabelText("Title"), "Maintenance");
    await fill(user, screen.getByLabelText("Message"), "Down on Sunday");
    await user.click(screen.getByRole("switch", { name: "Show a message on the sign-in page" }));
    await fill(user, screen.getByLabelText("Sign-in message"), "Authorised use only");
    await user.click(saveButton());
    expect(await screen.findByText("General settings saved.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([
      {
        systemMessageConfig: { enabled: true, title: "Maintenance", message: "Down on Sunday" },
        loginMessageConfig: { enabled: true, message: "Authorised use only" },
      },
    ]);
    expect(state.general.loginMessage).toEqual({ enabled: true, message: "Authorised use only" });
  });

  it("embeds an uploaded logo and can remove it", async () => {
    const user = userEvent.setup();
    const { container } = renderApp(PATH);
    await form();
    const input = container.querySelector<HTMLInputElement>('input[type="file"]')!;
    await user.upload(input, new File([new Uint8Array([137, 80, 78, 71])], "logo.png", { type: "image/png" }));
    expect(await screen.findByRole("img", { name: "Logo preview" })).toHaveAttribute("src", expect.stringMatching(/^data:image\/png;base64,/));
    expect(screen.getByLabelText("Logo")).toHaveValue("Uploaded image");
    await user.click(saveButton());
    expect(await screen.findByText("General settings saved.")).toBeInTheDocument();
    expect(state.general.logo).toMatch(/^data:image\/png;base64,/);
    await user.click(await screen.findByRole("button", { name: "Remove logo" }));
    await user.click(saveButton());
    await waitFor(() => expect(state.general.logo).toBe(""));
  });

  it("shows a refused save and keeps the changes", async () => {
    const user = userEvent.setup();
    server.use(http.patch("*/artifactory/api/system/configuration", () => HttpResponse.json({ errors: [{ status: 409, message: "Configuration is locked" }] }, { status: 409 })));
    renderApp(PATH);
    await form();
    await fill(user, await screen.findByLabelText("Server name"), "arsenal-eu-9");
    await user.click(saveButton());
    expect(await screen.findByRole("alert")).toHaveTextContent("Configuration is locked");
    expect(screen.getByLabelText("Server name")).toHaveValue("arsenal-eu-9");
  });

  it("shows an error with retry when the configuration cannot be read", async () => {
    const user = userEvent.setup();
    let fail = true;
    server.use(
      http.get("*/artifactory/api/system/configuration", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "boom" }] }, { status: 500 }) : undefined,
      ),
    );
    renderApp(PATH);
    const alert = await screen.findByRole("alert");
    fail = false;
    await user.click(within(alert).getByRole("button", { name: /retry/i }));
    expect(await screen.findByLabelText("Server name")).toHaveValue("arsenal-eu-1");
  });

  it("is listed on the settings page", async () => {
    renderApp("/admin/settings");
    expect(await screen.findByRole("link", { name: "General settings" })).toHaveAttribute("href", PATH);
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp(PATH);
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("button", { name: "Save" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp(PATH, "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Algemene instellingen" })).toBeInTheDocument();
    expect(await screen.findByLabelText("Eigen basis-URL")).toBeInTheDocument();
  });
});
