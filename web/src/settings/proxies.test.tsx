import { screen, waitFor, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import type { ProxyConfig } from "../api";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { proxyDraft, proxyPatch, proxyProblems, proxyUsers, readProxies, splitHosts } from "./proxiesModel";

const PATH = "/admin/settings/proxies";

async function fill(user: UserEvent, el: HTMLElement, text: string) {
  await user.clear(el);
  if (text) {
    await user.click(el);
    await user.paste(text);
  }
}
const table = async () => screen.findByRole("table");
const rowOf = async (key: string) => {
  const rows = within(await table()).getAllByRole("row");
  const row = rows.find((r) => within(r).queryByText(key, { exact: true }));
  if (!row) throw new Error(`no row ${key}`);
  return row;
};

const corp: ProxyConfig = {
  key: "corp",
  host: "p.test",
  port: 3128,
  username: "u",
  hasPassword: true,
  ntHost: "",
  domain: "",
  redirectedToHosts: [],
  defaultProxy: true,
};

describe("proxies model", () => {
  it("reads the proxies of a descriptor", () => {
    const xml = `<config xmlns="urn:x"><proxies>
      <proxy><key>a</key><host>h.test</host><port>8080</port><username>u</username><password>enc</password><redirectedToHosts>x.test, *.y.test</redirectedToHosts><defaultProxy>true</defaultProxy></proxy>
      <proxy><key>b</key><host>10.0.0.1</host><port>x</port><ntHost>NT</ntHost><domain>D</domain></proxy>
    </proxies></config>`;
    expect(readProxies(xml)).toEqual([
      { key: "a", host: "h.test", port: 8080, username: "u", hasPassword: true, ntHost: "", domain: "", redirectedToHosts: ["x.test", "*.y.test"], defaultProxy: true },
      { key: "b", host: "10.0.0.1", port: 0, username: "", hasPassword: false, ntHost: "NT", domain: "D", redirectedToHosts: [], defaultProxy: false },
    ]);
    expect(readProxies(`<config/>`)).toEqual([]);
    expect(readProxies("<nope/>")).toBeUndefined();
    expect(splitHosts(" a,b\nc  ")).toEqual(["a", "b", "c"]);
  });

  it("checks key, host, port, password and redirect hosts", () => {
    const d = proxyDraft();
    expect(proxyProblems(d, [])).toEqual({ key: "required", host: "required" });
    const ok = { ...d, key: "p1", host: "proxy.test", port: "3128" };
    expect(proxyProblems(ok, [])).toEqual({});
    expect(proxyProblems({ ...ok, key: "P1" }, ["p1"]).key).toBe("duplicate");
    expect(proxyProblems({ ...ok, host: "http://proxy.test" }, []).host).toBe("invalid");
    expect(proxyProblems({ ...ok, host: "proxy.test:80" }, []).host).toBe("invalid");
    expect(proxyProblems({ ...ok, port: "0" }, []).port).toBe("range");
    expect(proxyProblems({ ...ok, port: "70000" }, []).port).toBe("range");
    expect(proxyProblems({ ...ok, port: "" }, []).port).toBe("required");
    expect(proxyProblems({ ...ok, password: "s" }, []).password).toBe("needsUser");
    expect(proxyProblems({ ...ok, redirectedToHosts: "a.test\n*.b.test" }, [])).toEqual({});
    expect(proxyProblems({ ...ok, redirectedToHosts: "a.test, https://b" }, []).redirectedToHosts).toBe("invalid");
  });

  it("patches one proxy, keeps a stored password and moves the default", () => {
    const edit = { ...proxyDraft(corp), ntHost: " NT " };
    expect(proxyPatch(edit, [corp])).toEqual({
      proxies: { corp: { host: "p.test", port: 3128, username: "u", ntHost: "NT", domain: null, redirectedToHosts: null, defaultProxy: true } },
    });
    // Clearing the username removes the password too.
    expect((proxyPatch({ ...edit, username: "" }, [corp]).proxies as Record<string, Record<string, unknown>>).corp).toMatchObject({ username: null, password: null });
    const fresh = { ...proxyDraft(), key: "new", host: "n.test", port: "80", username: "x", password: "pw", redirectedToHosts: "a.test\nb.test", defaultProxy: true };
    expect(proxyPatch(fresh, [corp])).toEqual({
      proxies: {
        new: { host: "n.test", port: 80, username: "x", password: "pw", ntHost: null, domain: null, redirectedToHosts: "a.test,b.test", defaultProxy: true },
        corp: { defaultProxy: false },
      },
    });
  });

  it("finds the repositories that use a proxy", () => {
    const configs = { REMOTE: [{ key: "z", rclass: "remote" as const, packageType: "npm", proxy: "corp" }, { key: "a", rclass: "remote" as const, packageType: "npm", proxy: "corp" }], LOCAL: [{ key: "l", rclass: "local" as const, packageType: "npm" }] };
    expect(proxyUsers(configs, "corp")).toEqual([
      { key: "a", rclass: "remote" },
      { key: "z", rclass: "remote" },
    ]);
    expect(proxyUsers(undefined, "corp")).toEqual([]);
  });
});

describe("proxies page", () => {
  it("lists the proxies with address, credentials, default and usage", async () => {
    renderApp(PATH);
    expect(await screen.findByRole("heading", { name: "Outbound proxies" })).toBeInTheDocument();
    const corpRow = await rowOf("corp-proxy");
    expect(within(corpRow).getByText("proxy.corp.example.test:3128")).toBeInTheDocument();
    expect(within(corpRow).getByText("System default")).toBeInTheDocument();
    expect(within(corpRow).getByText("svc-arsenal")).toBeInTheDocument();
    expect(within(corpRow).getByText("mirror.example.test")).toBeInTheDocument();
    expect(await within(corpRow).findByRole("link", { name: "npm-remote" })).toHaveAttribute("href", "/admin/repositories/remote/npm-remote/edit");
    const lab = await rowOf("lab-proxy");
    expect(within(lab).getByText("NTLM LAB\\LAB-01")).toBeInTheDocument();
    expect(within(lab).getByText("Not used")).toBeInTheDocument();
  });

  it("is listed on the settings page", async () => {
    renderApp("/admin/settings");
    expect(await screen.findByRole("link", { name: "Outbound proxies" })).toHaveAttribute("href", PATH);
  });

  it("keeps non-admins out", async () => {
    state.isAdmin = false;
    renderApp(PATH);
    await waitFor(() => expect(screen.queryByRole("heading", { name: "Outbound proxies" })).not.toBeInTheDocument());
    expect(screen.queryByRole("button", { name: "New proxy" })).not.toBeInTheDocument();
  });

  it("filters by key or host", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await table();
    await user.type(screen.getByPlaceholderText("Filter by key or host"), "10.20");
    await waitFor(() => expect(within(screen.getByRole("table")).queryByText("corp-proxy")).not.toBeInTheDocument());
    expect(within(screen.getByRole("table")).getByText("lab-proxy")).toBeInTheDocument();
  });

  it("creates a proxy that becomes the default, checking fields inline", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "New proxy" }));
    const form = await screen.findByRole("form", { name: "Proxy" });
    await user.click(within(form).getByRole("button", { name: "Create" }));
    expect(within(form).getByText("Fix the marked fields first.")).toBeInTheDocument();
    expect(within(form).getByText("Enter the host.")).toBeInTheDocument();
    expect(state.configPatches).toHaveLength(0);

    await fill(user, within(form).getByLabelText("Key"), "dmz-proxy");
    await fill(user, within(form).getByLabelText("Host"), "https://dmz.test");
    expect(within(form).getByText("Enter a host name or IP address only, without a scheme, path or port.")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Host"), "dmz.test");
    await fill(user, within(form).getByLabelText("Port"), "3129");
    await fill(user, within(form).getByLabelText("Password"), "pw");
    expect(within(form).getByText("A password needs a username.")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Username"), "svc");
    await user.click(within(form).getByRole("switch", { name: "System default" }));
    expect(within(form).getByText("corp-proxy stops being the system default.")).toBeInTheDocument();
    await user.click(within(form).getByRole("button", { name: "Create" }));

    expect(await screen.findByText("Proxy dmz-proxy created.")).toBeInTheDocument();
    expect(state.configPatches.at(-1)).toEqual({
      proxies: {
        "dmz-proxy": { host: "dmz.test", port: 3129, username: "svc", password: "pw", ntHost: null, domain: null, redirectedToHosts: null, defaultProxy: true },
        "corp-proxy": { defaultProxy: false },
      },
    });
    const row = await rowOf("dmz-proxy");
    expect(within(row).getByText("System default")).toBeInTheDocument();
    expect(within(await rowOf("corp-proxy")).queryByText("System default")).not.toBeInTheDocument();
  });

  it("edits a proxy with a locked key and keeps the stored password", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "Edit proxy corp-proxy" }));
    const form = await screen.findByRole("form", { name: "Proxy" });
    expect(within(form).getByLabelText("Key")).toHaveAttribute("readonly");
    expect(within(form).getByText("A password is stored. Leave empty to keep it.")).toBeInTheDocument();
    await fill(user, within(form).getByLabelText("Port"), "3130");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Proxy corp-proxy saved.")).toBeInTheDocument();
    const sent = (state.configPatches.at(-1)?.proxies as Record<string, Record<string, unknown>>)["corp-proxy"];
    expect(sent.port).toBe(3130);
    expect(sent).not.toHaveProperty("password");
    expect(state.proxies.find((p) => p.key === "corp-proxy")?.password).toBe("stored");
    expect(within(await rowOf("corp-proxy")).getByText("proxy.corp.example.test:3130")).toBeInTheDocument();
  });

  it("shows a refused save in the dialog and keeps the draft", async () => {
    server.use(http.patch("*/artifactory/api/system/configuration", () => HttpResponse.json({ errors: [{ status: 409, message: "Proxy refused" }] }, { status: 409 })));
    const user = userEvent.setup();
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "Edit proxy lab-proxy" }));
    const form = await screen.findByRole("form", { name: "Proxy" });
    await fill(user, within(form).getByLabelText("NT domain"), "LAB2");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(await within(form).findByText("Proxy refused")).toBeInTheDocument();
    expect(within(form).getByLabelText("NT domain")).toHaveValue("LAB2");
  });

  it("blocks deleting a proxy in use and deletes an unused one", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await within(await rowOf("corp-proxy")).findByRole("link", { name: "npm-remote" });
    await user.click(screen.getByRole("button", { name: "Delete proxy corp-proxy" }));
    let dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(/cannot be deleted while repositories use it/)).toBeInTheDocument();
    expect(within(dialog).getByRole("link", { name: "npm-remote" })).toBeInTheDocument();
    expect(within(dialog).queryByRole("button", { name: "Delete" })).not.toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());

    await user.click(screen.getByRole("button", { name: "Delete proxy lab-proxy" }));
    dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Proxy lab-proxy deleted.")).toBeInTheDocument();
    expect(state.configPatches.at(-1)).toEqual({ proxies: { "lab-proxy": null } });
    await waitFor(() => expect(within(screen.getByRole("table")).queryByText("lab-proxy")).not.toBeInTheDocument());
  });

  it("does not delete while the usage check failed, and retries it", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/repositories/configurations", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "boom" }] }, { status: 500 }) : HttpResponse.json({ REMOTE: [] }),
      ),
    );
    const user = userEvent.setup();
    renderApp(PATH);
    expect(await screen.findByText(/Could not check which repositories use the proxies/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Delete proxy lab-proxy" }));
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(/cannot be deleted yet/)).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Delete" })).toBeDisabled();
    fail = false;
    await user.click(within(dialog).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(within(dialog).getByRole("button", { name: "Delete" })).toBeEnabled());
  });

  it("shows the empty state", async () => {
    state.proxies = [];
    renderApp(PATH);
    expect(await screen.findByText("No proxies yet")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "New proxy" }).length).toBeGreaterThan(0);
  });

  it("shows a failed read with retry", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/system/configuration", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "down" }] }, { status: 500 }) : HttpResponse.text("<config/>", { headers: { "Content-Type": "application/xml" } }),
      ),
    );
    const user = userEvent.setup();
    renderApp(PATH);
    expect(await screen.findByText("down")).toBeInTheDocument();
    fail = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("No proxies yet")).toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp(PATH, "nl");
    expect(await screen.findByRole("heading", { name: "Uitgaande proxy's" })).toBeInTheDocument();
  });
});
