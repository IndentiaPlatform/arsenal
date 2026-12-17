import { screen, waitFor } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { emailProblem, MAIL_DEFAULTS, mailDraft, mailPatch, mailProblems, readMail, type MailSettings } from "./mailModel";

const PATH = "/admin/settings/mail";

async function fill(user: UserEvent, el: HTMLElement, text: string) {
  await user.clear(el);
  if (text) {
    await user.click(el);
    await user.paste(text);
  }
}
const form = async () => screen.findByRole("form", { name: "Mail server" });
const saveButton = () => screen.getByRole("button", { name: "Save" });
const sendButton = () => screen.getByRole("button", { name: "Send test mail" });

const STORED: MailSettings = {
  enabled: true,
  host: "smtp.a.test",
  port: 587,
  username: "u",
  hasPassword: true,
  from: "a@a.test",
  subjectPrefix: "[A]",
  artifactoryUrl: "",
  security: "tls",
};

describe("mail settings model", () => {
  it("reads the mail server of a descriptor, with defaults when it has none", () => {
    const xml = `<config xmlns="urn:x"><mailServer><enabled>true</enabled><host>smtp.a.test</host><port>465</port>
      <username>u</username><password>AM.x</password><from>a@a.test</from><tls>true</tls><ssl>true</ssl></mailServer></config>`;
    expect(readMail(xml)).toEqual({ ...STORED, port: 465, subjectPrefix: MAIL_DEFAULTS.subjectPrefix, security: "ssl" });
    expect(readMail(`<config xmlns="urn:x"/>`)).toEqual(MAIL_DEFAULTS);
    expect(readMail(`<config xmlns="urn:x"><mailServer><subjectPrefix/><port>x</port></mailServer></config>`)).toMatchObject({
      subjectPrefix: "",
      port: 25,
      hasPassword: false,
    });
    expect(readMail("<nope/>")).toBeUndefined();
  });

  it("checks fields; a host is only required while mail is on", () => {
    const d = mailDraft(MAIL_DEFAULTS);
    expect(mailProblems(d)).toEqual({});
    expect(mailProblems({ ...d, enabled: true })).toEqual({ host: "required" });
    expect(
      mailProblems({ ...d, host: "smtp://x", port: "70000", password: "p", from: "nobody", artifactoryUrl: "ftp://x" }),
    ).toEqual({ host: "host", port: "port", password: "needsUser", from: "email", artifactoryUrl: "url" });
    expect(mailProblems({ ...d, host: "[::1]", port: "25" })).toEqual({});
    expect(emailProblem(" ")).toBe("required");
    expect(emailProblem("me@example.test")).toBeUndefined();
  });

  it("patches only what changed; a typed password is sent, no username removes the stored one", () => {
    const d = mailDraft(STORED);
    expect(mailPatch(STORED, d)).toBeUndefined();
    expect(mailPatch(STORED, { ...d, host: " smtp.b.test ", security: "ssl", port: "465", password: "new" })).toEqual({
      mailServer: { host: "smtp.b.test", port: 465, tls: false, ssl: true, password: "new" },
    });
    expect(mailPatch(STORED, { ...d, username: "" })).toEqual({ mailServer: { username: "", password: null } });
    expect(mailPatch(STORED, { ...d, artifactoryUrl: "https://x.test/" })).toEqual({ mailServer: { artifactoryUrl: "https://x.test" } });
  });
});

describe("mail settings page", () => {
  it("shows the stored settings without the password", async () => {
    renderApp(PATH);
    expect(await screen.findByRole("heading", { level: 1, name: "Mail server" })).toBeInTheDocument();
    expect(await screen.findByLabelText("Host")).toHaveValue("smtp.example.test");
    expect(screen.getByLabelText("Port")).toHaveValue("587");
    expect(screen.getByLabelText("Connection security")).toHaveValue("tls");
    expect(screen.getByLabelText("Username")).toHaveValue("arsenal-mailer");
    expect(screen.getByLabelText("Password")).toHaveValue("");
    expect(screen.getByText("A password is stored. Leave this empty to keep it.")).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Send mail" })).toBeChecked();
    expect(saveButton()).toBeDisabled();
  });

  it("saves the changed values as one patch and keeps the stored password", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await fill(user, await screen.findByLabelText("Host"), "mail.example.test");
    // Switching the connection type follows its usual port.
    await user.selectOptions(screen.getByLabelText("Connection security"), "ssl");
    expect(screen.getByLabelText("Port")).toHaveValue("465");
    await fill(user, screen.getByLabelText("Subject prefix"), "[Repo]");
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
    // The test waits for the changes.
    expect(sendButton()).toBeDisabled();
    expect(screen.getByText(/Save or discard your changes first/)).toBeInTheDocument();
    await user.click(saveButton());
    expect(await screen.findByText("Mail server settings saved.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([{ mailServer: { host: "mail.example.test", port: 465, subjectPrefix: "[Repo]", tls: false, ssl: true } }]);
    expect(state.mail).toMatchObject({ host: "mail.example.test", port: 465, ssl: true, tls: false, password: "mail-secret" });
    await waitFor(() => expect(saveButton()).toBeDisabled());
    expect(sendButton()).toBeEnabled();
  });

  it("removes the password with the username, and checks fields before saving", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await user.clear(await screen.findByLabelText("Username"));
    expect(screen.getByText("Without a username the stored password is removed when you save.")).toBeInTheDocument();
    await fill(user, screen.getByLabelText("From address"), "not-an-address");
    expect(screen.getByText("Enter an address like name@example.com.")).toBeInTheDocument();
    await user.click(saveButton());
    expect(screen.getByText("Correct 1 field(s) before saving.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([]);
    await fill(user, screen.getByLabelText("From address"), "");
    await user.click(saveButton());
    expect(await screen.findByText("Mail server settings saved.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([{ mailServer: { username: "", from: "", password: null } }]);
    expect(state.mail.password).toBe("");
    expect(await screen.findByText("Enter a username first.")).toBeInTheDocument();
    expect(screen.getByLabelText("Password")).toBeDisabled();
  });

  it("needs a host while mail is on, and shows the server's refusal with the draft kept", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await user.clear(await screen.findByLabelText("Host"));
    await user.click(saveButton());
    expect(screen.getByText("Required while mail is on.")).toBeInTheDocument();
    await fill(user, screen.getByLabelText("Host"), "smtp2.example.test");
    server.use(http.patch("*/artifactory/api/system/configuration", () => HttpResponse.json({ errors: [{ status: 409, message: "Mail settings locked" }] }, { status: 409 })));
    await user.click(saveButton());
    expect(await screen.findByRole("alert")).toHaveTextContent("Mail settings locked");
    expect(screen.getByLabelText("Host")).toHaveValue("smtp2.example.test");
  });

  it("discards changes", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await fill(user, await screen.findByLabelText("Port"), "2525");
    await user.click(screen.getByRole("button", { name: "Discard changes" }));
    expect(screen.getByLabelText("Port")).toHaveValue("587");
    expect(saveButton()).toBeDisabled();
  });

  it("sends a test mail and shows the result or the server's reply", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await user.click(sendButton());
    expect(screen.getByText("Required while mail is on.")).toBeInTheDocument();
    expect(state.smtpTests).toEqual([]);
    await fill(user, screen.getByLabelText("Recipient"), "ops@example.test");
    await user.click(sendButton());
    expect(await screen.findByRole("note")).toHaveTextContent("Test email sent to ops@example.test");
    expect(state.smtpTests).toEqual(["ops@example.test"]);

    state.smtpRefusal = "535 5.7.8 Authentication credentials invalid";
    await user.click(sendButton());
    expect(await screen.findByRole("alert")).toHaveTextContent("The test mail was not sent: SMTP test failed: 535 5.7.8 Authentication credentials invalid");
  });

  it("asks to turn mail on before testing", async () => {
    state.mail.enabled = false;
    renderApp(PATH);
    await form();
    expect(await screen.findByText("Turn on Send mail and save first.")).toBeInTheDocument();
    expect(sendButton()).toBeDisabled();
  });

  it("shows an error with retry when the configuration cannot be read", async () => {
    let fail = true;
    server.use(http.get("*/artifactory/api/system/configuration", () => (fail ? HttpResponse.json({ errors: [{ status: 500, message: "Boom" }] }, { status: 500 }) : undefined)));
    const user = userEvent.setup();
    renderApp(PATH);
    expect(await screen.findByText("Boom")).toBeInTheDocument();
    fail = false;
    await user.click(screen.getByRole("button", { name: /retry/i }));
    expect(await screen.findByLabelText("Host")).toHaveValue("smtp.example.test");
  });

  it("is listed on the settings page and hidden from non-admins", async () => {
    const view = renderApp("/admin/settings");
    expect(await screen.findByRole("link", { name: "Mail server" })).toHaveAttribute("href", "/admin/settings/mail");
    view.unmount();
    state.isAdmin = false;
    renderApp(PATH);
    await waitFor(() => expect(screen.queryByRole("form", { name: "Mail server" })).not.toBeInTheDocument());
    expect(screen.queryByLabelText("Host")).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp(PATH, "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Mailserver" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Testmail versturen" })).toBeInTheDocument();
  });
});
