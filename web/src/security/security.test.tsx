import { screen, waitFor, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { renderApp } from "../test/render";
import {
  expirationBody,
  expirationChanged,
  expirationDraft,
  expirationProblem,
  lockPolicyFromAccess,
  lockPolicyFromClassic,
  policyDraft,
  policyPatch,
  policyProblems,
  readBasicAuthentication,
  readSystemSecurity,
} from "./model";

const PATH = "/admin/settings/security";
const region = (name: string) => screen.findByRole("region", { name });
const form = (name: string) => screen.findByRole("form", { name });

async function setField(user: UserEvent, label: string, value: string) {
  const el = await screen.findByLabelText(label);
  await user.clear(el);
  if (value) await user.type(el, value);
}

describe("security settings model", () => {
  it("reads the security descriptor as XML or JSON", () => {
    const xml = `<security xmlns="urn:x"><anonAccessEnabled>true</anonAccessEnabled><hideUnauthorizedResources>false</hideUnauthorizedResources>
      <buildGlobalBasicReadAllowed>TRUE</buildGlobalBasicReadAllowed><passwordSettings><encryptionPolicy>required</encryptionPolicy></passwordSettings>
      <userLockPolicy><anonAccessEnabled>false</anonAccessEnabled></userLockPolicy></security>`;
    expect(readSystemSecurity(xml)).toEqual({ anonymousAccess: true, hideUnauthorized: false, buildBasicRead: true, encryptionPolicy: "REQUIRED" });
    expect(readSystemSecurity(`{"anonAccessEnabled":false,"hideUnauthorizedResources":"true","passwordSettings":{"encryptionPolicy":"unsupported"}}`)).toEqual({
      anonymousAccess: false,
      hideUnauthorized: true,
      encryptionPolicy: "UNSUPPORTED",
    });
    expect(readSystemSecurity("<security/>")).toEqual({});
    expect(readSystemSecurity("<config/>")).toBeUndefined();
    expect(readSystemSecurity("{broken")).toBeUndefined();
    expect(readSystemSecurity("not xml")).toBeUndefined();
    expect(readSystemSecurity("  ")).toBeUndefined();
  });

  it("reads basic authentication and both lock policies", () => {
    expect(readBasicAuthentication(true)).toBe(true);
    expect(readBasicAuthentication("false")).toBe(false);
    expect(readBasicAuthentication({ basic_authentication_enabled: false })).toBe(false);
    expect(readBasicAuthentication({ enabled: true })).toBe(true);
    expect(readBasicAuthentication(undefined)).toBeUndefined();
    expect(lockPolicyFromAccess({ enabled: true, max_login_attempts: 3 })).toEqual({ enabled: true, attempts: 3, source: "access" });
    // This backend's Access answer names the limit `attempts` (and `loginAttempts`).
    expect(lockPolicyFromAccess({ enabled: true, attempts: 5, loginAttempts: 5 })).toEqual({ enabled: true, attempts: 5, source: "access" });
    expect(lockPolicyFromClassic({ enabled: false, loginAttempts: 7 })).toEqual({ enabled: false, attempts: 7, source: "classic" });
    expect(lockPolicyFromClassic({})).toEqual({ enabled: undefined, attempts: undefined, source: "classic" });
  });

  it("checks the password policy and sends only what changed", () => {
    const stored = { length: 8, uppercase: 1, lowercase: 1, digit: 1, special_char: 0 };
    const d = policyDraft(stored);
    expect(d).toEqual({ length: "8", uppercase: "1", lowercase: "1", digit: "1", special_char: "0" });
    expect(policyProblems(d)).toEqual({});
    expect(policyPatch(stored, d)).toBeUndefined();
    expect(policyPatch(stored, { ...d, length: "12", special_char: "1" })).toEqual({ length: 12, special_char: 1 });
    expect(policyProblems({ ...d, length: "" })).toEqual({ length: "required" });
    expect(policyProblems({ ...d, length: "0" })).toEqual({ length: "min" });
    expect(policyProblems({ ...d, digit: "1.5" })).toEqual({ digit: "whole" });
    expect(policyProblems({ ...d, uppercase: "200" })).toEqual({ uppercase: "max" });
    expect(policyProblems({ ...d, length: "2" })).toEqual({ length: "classes" });
    expect(policyProblems({ ...d, length: "3" })).toEqual({});
    expect(policyDraft({})).toEqual({ length: "", uppercase: "", lowercase: "", digit: "", special_char: "" });
  });

  it("checks and builds the expiration policy", () => {
    const stored = { enabled: true, passwordMaxAge: 90, notifyByEmail: false };
    const d = expirationDraft(stored);
    expect(d).toEqual({ enabled: true, days: "90", notify: false });
    expect(expirationChanged(stored, d)).toBe(false);
    expect(expirationProblem({ ...d, days: "" })).toBe("required");
    expect(expirationProblem({ ...d, days: "0" })).toBe("range");
    expect(expirationProblem({ ...d, days: "1000" })).toBe("range");
    expect(expirationProblem({ ...d, enabled: false, days: "" })).toBeUndefined();
    expect(expirationBody(stored, { ...d, days: "30", notify: true })).toEqual({ enabled: true, passwordMaxAge: 30, notifyByEmail: true });
    // Switched off with the days cleared: the stored number is kept.
    expect(expirationBody(stored, { enabled: false, days: "", notify: false })).toEqual({ enabled: false, passwordMaxAge: 90, notifyByEmail: false });
    expect(expirationBody({}, { enabled: false, days: "", notify: false })).toEqual({ enabled: false, notifyByEmail: false });
    // The days do not count while expiry is off.
    expect(expirationChanged({ enabled: false, passwordMaxAge: 90 }, { enabled: false, days: "5", notify: false })).toBe(false);
    expect(expirationChanged(stored, { ...d, days: "30" })).toBe(true);
  });
});

describe("security settings page", () => {
  it("shows the switches, the policies and the lock policy", async () => {
    renderApp(PATH);
    const general = await region("General");
    await within(general).findByText("Allow anonymous access");
    const value = (label: string) => within(general).getByText(label).closest("div")!.querySelector("dd")!;
    expect(value("Allow anonymous access")).toHaveTextContent("Off");
    expect(value("Hide existence of unauthorized resources")).toHaveTextContent("On");
    expect(value("Basic read of build information")).toHaveTextContent("Off");
    expect(value("Password encryption policy")).toHaveTextContent("Supported");
    await waitFor(() => expect(value("Basic authentication")).toHaveTextContent("On"));

    expect(await screen.findByLabelText("Minimum length")).toHaveValue("8");
    expect(screen.getByLabelText("Special characters")).toHaveValue("0");
    expect(await screen.findByLabelText("Expire after (days)")).toHaveValue("90");
    expect(screen.getByRole("switch", { name: "Passwords expire" })).toBeChecked();
    expect(screen.getByRole("switch", { name: "Notify by e-mail" })).toBeChecked();
    const lock = await region("User lock policy");
    expect(await within(lock).findByText("5")).toBeInTheDocument();
    expect(within(lock).queryByText(/repository service/)).not.toBeInTheDocument();
    // Nothing to save until something changes.
    expect(screen.getByRole("button", { name: "Save password policy" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Save expiration policy" })).toBeDisabled();
  });

  it("checks the password policy inline and saves the changed fields", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await setField(user, "Minimum length", "2");
    expect(await screen.findByText("The minimums of each kind together exceed the length.")).toBeInTheDocument();
    expect(screen.getByLabelText("Minimum length")).toHaveAttribute("aria-invalid", "true");
    await setField(user, "Minimum length", "");
    expect(screen.getByText("Enter a number.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save password policy" }));
    expect(state.securityCalls).toEqual([]);

    await setField(user, "Minimum length", "12");
    await setField(user, "Special characters", "1");
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save password policy" }));
    expect(await screen.findByText("The password policy was saved.")).toBeInTheDocument();
    expect(state.securityCalls).toEqual(['patch-policy:{"length":12,"special_char":1}']);
    await waitFor(() => expect(screen.getByLabelText("Minimum length")).toHaveValue("12"));
    expect(screen.getByRole("button", { name: "Save password policy" })).toBeDisabled();
  });

  it("shows a refusal of the password policy and discards changes", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await setField(user, "Minimum length", "100");
    await user.click(screen.getByRole("button", { name: "Save password policy" }));
    const f = await form("Password policy");
    expect(await within(f).findByRole("alert")).toHaveTextContent("length must not exceed 64");
    await user.click(within(f).getByRole("button", { name: "Discard changes" }));
    expect(screen.getByLabelText("Minimum length")).toHaveValue("8");
  });

  it("changes the expiration policy, checks the days and shows a refusal", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    const f = await form("Password expiration");
    await setField(user, "Expire after (days)", "");
    expect(within(f).getByText("Enter the number of days.")).toBeInTheDocument();
    await setField(user, "Expire after (days)", "400");
    await user.click(within(f).getByRole("button", { name: "Save expiration policy" }));
    expect(await within(f).findByRole("alert")).toHaveTextContent("passwordMaxAge must not exceed 365");

    await setField(user, "Expire after (days)", "90");
    await user.click(within(f).getByRole("switch", { name: "Passwords expire" }));
    expect(within(f).getByLabelText("Expire after (days)")).toBeDisabled();
    await user.click(within(f).getByRole("button", { name: "Save expiration policy" }));
    // The form remounts with the stored values after a save.
    expect(await screen.findByText("The expiration policy was saved.")).toBeInTheDocument();
    expect(state.securityCalls.at(-1)).toBe('put-expiry:{"enabled":false,"notifyByEmail":true,"passwordMaxAge":90}');
    expect(state.passwordExpirationPolicy).toEqual({ enabled: false, notifyByEmail: true, passwordMaxAge: 90 });
  });

  it("falls back to the classic lock policy and retries when both fail", async () => {
    const user = userEvent.setup();
    state.accessLockPolicy = null;
    const { unmount } = renderApp(PATH);
    const lock = await region("User lock policy");
    expect(await within(lock).findByText("4")).toBeInTheDocument();
    expect(within(lock).getByText(/repository service/)).toBeInTheDocument();
    unmount();

    state.classicLockPolicy = null;
    renderApp(PATH);
    const again = await region("User lock policy");
    expect(await within(again).findByRole("alert")).toHaveTextContent("Lock policy unavailable");
    state.accessLockPolicy = { enabled: false };
    await user.click(within(again).getByRole("button", { name: "Retry" }));
    expect(await within(again).findByText("Unknown")).toBeInTheDocument();
  });

  it("shows errors with retry, an unreadable and an empty configuration", async () => {
    const user = userEvent.setup();
    state.systemSecurity = null;
    state.passwordPolicy = null;
    state.basicAuthentication = null;
    const { unmount } = renderApp(PATH);
    const general = await region("General");
    expect(await within(general).findByRole("alert")).toHaveTextContent("Security configuration unavailable");
    expect(await screen.findByText("Password policy unavailable")).toBeInTheDocument();
    const basicRetry = await within(general).findByRole("button", { name: "Could not be read, retry" });

    state.systemSecurity = "<security/>";
    state.passwordPolicy = {};
    state.basicAuthentication = false;
    await user.click(within(general).getByRole("button", { name: "Retry" }));
    expect(await within(general).findByText("The security configuration names none of these switches.")).toBeInTheDocument();
    await user.click(basicRetry);
    await waitFor(() => expect(within(general).getByText("Basic authentication").closest("div")).toHaveTextContent("Off"));
    const retries = screen.getAllByRole("button", { name: "Retry" });
    await user.click(retries[0]);
    expect(await screen.findByText("The server has no password rules yet; enter them to set them.")).toBeInTheDocument();
    expect(screen.getByLabelText("Minimum length")).toHaveValue("");
    unmount();

    state.systemSecurity = "not xml";
    renderApp(PATH);
    expect(await within(await region("General")).findByText("The security configuration could not be read.")).toBeInTheDocument();
  });

  it("is listed on the settings page and hidden from non-admins", async () => {
    const user = userEvent.setup();
    const { unmount } = renderApp("/admin/settings");
    await user.click(await screen.findByRole("link", { name: "Security settings" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Security settings" })).toBeInTheDocument();
    unmount();

    state.isAdmin = false;
    renderApp(PATH);
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("button", { name: "Save password policy" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp(PATH, "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Beveiligingsinstellingen" })).toBeInTheDocument();
    expect(await screen.findByLabelText("Minimale lengte")).toHaveValue("8");
    expect(await screen.findByText("Bestaan van niet-toegestane items verbergen")).toBeInTheDocument();
  });
});
