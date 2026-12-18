import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  configDiff,
  createBody,
  fieldProblems,
  keyProblem,
  newConfig,
  reindexPath,
  tabsFor,
  withDefaults,
} from "./editorModel";
import { readRecentRepos } from "./model";

const repo = (key: string) => state.repos.find((r) => r.key === key);

describe("repository editor model", () => {
  it("checks keys like the server does", () => {
    expect(keyProblem("", "local")).toBe("required");
    expect(keyProblem("a b", "local")).toBe("chars");
    expect(keyProblem("a@b", "local")).toBe("chars");
    expect(keyProblem("x".repeat(65), "local")).toBe("length");
    expect(keyProblem("1abc._-Z", "local")).toBeUndefined();
    expect(keyProblem("npm-cache", "remote")).toBe("cacheSuffix");
    expect(keyProblem("npm-cache", "local")).toBeUndefined();
  });

  it("fills defaults per class and package type and validates fields", () => {
    const local = newConfig("local", "maven");
    expect(local).toMatchObject({ includesPattern: "**/*", repoLayoutRef: "maven-2-default", handleSnapshots: true, maxUniqueSnapshots: 0 });
    expect(local.url).toBeUndefined();
    const remote = newConfig("remote", "cargo");
    expect(remote).toMatchObject({ retrievalCachePeriodSecs: 7200, socketTimeoutMillis: 15000, repoLayoutRef: "simple-default", gitRegistryUrl: "", cargoInternalIndex: false });
    expect(remote.maxUniqueSnapshots).toBeUndefined();

    expect(fieldProblems(remote)).toEqual({ url: "required" });
    expect(fieldProblems({ ...remote, url: "ftp://x" })).toEqual({ url: "url" });
    expect(fieldProblems({ ...remote, url: "https://x.test", gitRegistryUrl: "nope", hardFail: true, socketTimeoutMillis: "5s" })).toEqual({
      gitRegistryUrl: "url",
      socketTimeoutMillis: "number",
    });
    expect(fieldProblems({ ...local, maxUniqueSnapshots: -1 })).toEqual({ maxUniqueSnapshots: "number" });
  });

  it("sends only changed fields on update and no empty credentials on create", () => {
    const stored = withDefaults({ key: "r", rclass: "remote", packageType: "npm", url: "https://a.test", password: "***", description: "x" });
    expect(stored.password).toBe("");
    expect(stored.retrievalCachePeriodSecs).toBe(7200);
    expect(configDiff(stored, { ...stored })).toEqual({});
    expect(configDiff(stored, { ...stored, description: "y", offline: true, key: "other" })).toEqual({ description: "y", offline: true });
    expect(configDiff(stored, { ...stored, password: "new" })).toEqual({ password: "new" });

    const body = createBody({ ...newConfig("remote", "npm"), key: " npm-up ", url: " https://registry.test " });
    expect(body).toMatchObject({ key: "npm-up", url: "https://registry.test" });
    expect(body).not.toHaveProperty("password");
    expect(body).not.toHaveProperty("proxy");
  });

  it("knows the reindex endpoint of each package type and the tabs of each class", () => {
    expect(reindexPath("npm", "a b")).toBe("npm/a%20b/reindex");
    expect(reindexPath("Debian", "deb")).toBe("deb/reindex/deb");
    expect(reindexPath("cran", "c")).toBe("cran/reindex/c");
    expect(reindexPath("maven", "m")).toBeUndefined();
    expect(tabsFor("remote")).toEqual(["basic", "advanced", "replications"]);
    expect(tabsFor("local")).toContain("multi-site");
    expect(tabsFor("federated")).toEqual(["basic", "federation", "advanced"]);
  });
});

describe("create repository wizard", () => {
  it("creates a local repository: package type, key check, defaults, then the editor", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/new/local");
    expect(await screen.findByRole("heading", { name: "New local repository" })).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Steps" })).toBeInTheDocument();
    const continueBtn = screen.getByRole("button", { name: /Continue/ });
    expect(continueBtn).toBeDisabled();

    await user.click(within(await screen.findByRole("radiogroup", { name: "Package type" })).getByRole("radio", { name: "Maven" }));
    expect(screen.getByRole("radio", { name: "Maven" })).toHaveAttribute("aria-checked", "true");
    await user.click(continueBtn);

    const key = await screen.findByRole("textbox", { name: "Repository key" });
    expect(screen.getByRole("combobox", { name: "Repository layout" })).toHaveValue("maven-2-default");
    await user.type(key, "libs-release-local");
    expect(await screen.findByText("A repository with this key already exists.")).toBeInTheDocument();
    expect(key).toHaveAttribute("aria-invalid", "true");
    expect(screen.getByRole("button", { name: /Continue/ })).toBeDisabled();

    await user.clear(key);
    await user.type(key, "a b");
    expect(screen.getByText("Use only letters, digits, dots, underscores and hyphens.")).toBeInTheDocument();
    await user.clear(key);
    await user.type(key, "libs-new");
    expect(await screen.findByText("The key is free.")).toBeInTheDocument();
    await user.type(screen.getByRole("textbox", { name: "Description" }), "New libraries");
    await user.click(screen.getByRole("button", { name: /Continue/ }));

    expect(await screen.findByRole("switch", { name: "Handle snapshots" })).toBeChecked();
    await user.click(screen.getByRole("switch", { name: "Redirect downloads" }));
    await user.click(screen.getByRole("button", { name: /Create repository/ }));

    expect(await screen.findByText("Repository libs-new created.", undefined, { timeout: 3000 })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Edit libs-new" })).toBeInTheDocument();
    expect(repo("libs-new")).toMatchObject({
      rclass: "local",
      packageType: "maven",
      description: "New libraries",
      downloadRedirect: true,
      handleSnapshots: true,
      includesPattern: "**/*",
    });
    expect(readRecentRepos()[0]).toBe("libs-new");
  });

  it("does not skip ahead through the step list before a type is chosen", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/new/local");
    const steps = await screen.findByRole("navigation", { name: "Steps" });
    await user.click(within(steps).getByRole("button", { name: /Advanced/ }));
    expect(within(steps).getByRole("button", { name: /Package type/ })).toHaveAttribute("aria-current", "step");
  });

  it("creates a remote Cargo repository after testing the connection", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/new/remote");
    await user.click(await screen.findByRole("radio", { name: "Cargo" }));
    await user.click(screen.getByRole("button", { name: /Continue/ }));

    const key = await screen.findByRole("textbox", { name: "Repository key" });
    await user.type(key, "crates-cache");
    expect(screen.getByText("A remote repository key may not end in -cache.")).toBeInTheDocument();
    await user.clear(key);
    await user.type(key, "crates-remote");
    expect(await screen.findByText("The key is free.")).toBeInTheDocument();

    // The URL is required and must be absolute.
    expect(screen.getByRole("button", { name: /Continue/ })).toBeDisabled();
    const url = screen.getByRole("textbox", { name: "URL" });
    await user.type(url, "crates.test");
    expect(screen.getByText("Enter an absolute http or https URL.")).toBeInTheDocument();
    await user.clear(url);
    await user.type(url, "https://unreachable.test");
    await user.click(screen.getByRole("button", { name: "Test connection" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Connection failed: Connection failed: could not reach https://unreachable.test");
    await user.clear(url);
    await user.type(url, "https://index.crates.test");
    expect(screen.queryByText(/Connection failed/)).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Test connection" }));
    expect(await screen.findByText("Connection successful.")).toBeInTheDocument();

    await user.type(screen.getByRole("textbox", { name: "Registry index URL" }), "https://github.test/index");
    await user.click(screen.getByRole("switch", { name: "Sparse index" }));
    await user.click(screen.getByRole("button", { name: /Continue/ }));

    const timeout = await screen.findByRole("textbox", { name: "Socket timeout (milliseconds)" });
    await user.clear(timeout);
    await user.type(timeout, "5s");
    expect(screen.getByText("Enter a whole number of 0 or more.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Create repository/ })).toBeDisabled();
    await user.clear(timeout);
    await user.type(timeout, "30000");
    await user.click(screen.getByRole("button", { name: /Create repository/ }));

    expect(await screen.findByRole("button", { name: "Save" }, { timeout: 3000 })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Edit crates-remote" })).toBeInTheDocument();
    expect(repo("crates-remote")).toMatchObject({
      rclass: "remote",
      packageType: "cargo",
      url: "https://index.crates.test",
      gitRegistryUrl: "https://github.test/index",
      cargoInternalIndex: true,
      socketTimeoutMillis: 30000,
      retrievalCachePeriodSecs: 7200,
    });
  });

  it("shows the server's error and stays on the last step when create fails", async () => {
    server.use(http.put("*/artifactory/api/repositories/:key", () => HttpResponse.json({ errors: [{ status: 400, message: "Quota reached" }] }, { status: 400 })));
    const user = userEvent.setup();
    renderApp("/admin/repositories/new/local");
    await user.click(await screen.findByRole("radio", { name: "Generic" }));
    await user.click(screen.getByRole("button", { name: /Continue/ }));
    await user.type(await screen.findByRole("textbox", { name: "Repository key" }), "files");
    await screen.findByText("The key is free.");
    await user.click(screen.getByRole("button", { name: /Continue/ }));
    await user.click(await screen.findByRole("button", { name: /Create repository/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Quota reached");
    expect(screen.getByRole("heading", { name: "New local repository" })).toBeInTheDocument();
  });

  it("lets the key through when the existence check is unavailable", async () => {
    server.use(http.get("*/artifactory/api/repositories/existence", () => HttpResponse.json({ errors: [{ status: 501, message: "Not implemented" }] }, { status: 501 })));
    const user = userEvent.setup();
    renderApp("/admin/repositories/new/local");
    await user.click(await screen.findByRole("radio", { name: "npm" }));
    await user.click(screen.getByRole("button", { name: /Continue/ }));
    await user.type(await screen.findByRole("textbox", { name: "Repository key" }), "npm-local");
    expect(await screen.findByText("Could not check the key; the server checks it again on create.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Continue/ })).toBeEnabled();
  });

  it("explains that unknown classes have no editor", async () => {
    renderApp("/admin/repositories/new/release-bundles");
    expect(await screen.findByText("This editor handles local, remote, virtual and federated repositories")).toBeInTheDocument();
    expect(screen.getByText("Editing release-bundles repositories is not available yet.")).toBeInTheDocument();
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp("/admin/repositories/new/local");
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
    expect(screen.queryByRole("radiogroup")).not.toBeInTheDocument();
  });

  it("opens from the New repository menu of the list", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/repositories?project=alpha");
    const trigger = await screen.findByRole("button", { name: /New repository/ });
    trigger.focus();
    await user.keyboard("{Enter}");
    await user.click(await screen.findByRole("menuitem", { name: "Remote repository" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/repositories/new/remote"));
    expect(router.state.location.search).toBe("?project=alpha");
  });
});

describe("edit repository", () => {
  it("saves only the changed fields and keeps the stored password", async () => {
    let sent: unknown;
    server.use(
      http.post("*/artifactory/api/repositories/:key", async ({ request }) => {
        sent = await request.clone().json();
        return undefined;
      }),
    );
    const user = userEvent.setup();
    renderApp("/admin/repositories/remote/npm-remote/edit");
    const save = await screen.findByRole("button", { name: "Save" });
    expect(screen.getByRole("heading", { name: "Edit npm-remote" })).toBeInTheDocument();
    expect(screen.getByText("npm · Remote repository")).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "Repository key" })).not.toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "Multi-site" })).not.toBeInTheDocument();
    expect(save).toBeDisabled();
    expect(screen.getByLabelText("Password or token")).toHaveValue("");
    expect(screen.getByText("Leave empty to keep the stored password.")).toBeInTheDocument();

    expect(screen.getByRole("switch", { name: "Offline" })).toBeChecked();
    await user.click(screen.getByRole("switch", { name: "Offline" }));
    await user.type(screen.getByRole("textbox", { name: "Description" }), "npm upstream");
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
    await user.click(save);

    expect(await screen.findByText("Changes to npm-remote saved.")).toBeInTheDocument();
    expect(sent).toEqual({ offline: false, description: "npm upstream" });
    expect(repo("npm-remote")).toMatchObject({ offline: false, description: "npm upstream" });
    await waitFor(() => expect(screen.getByRole("button", { name: "Save" })).toBeDisabled());
    expect(readRecentRepos()[0]).toBe("npm-remote");
  });

  it("discards changes and blocks saving an invalid URL", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/remote/npm-remote/edit");
    const url = await screen.findByRole("textbox", { name: "URL" });
    await user.clear(url);
    expect(screen.getByText("Enter the upstream URL.")).toBeInTheDocument();
    expect(screen.getByText("Fix the marked fields first.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Discard changes" }));
    expect(url).toHaveValue("https://registry.npmjs.org");
  });

  it("keeps the tab in the URL and shows the later tabs of a local repository", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/repositories/local/libs-release-local/edit?tab=advanced");
    expect(await screen.findByRole("tab", { name: "Advanced" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("textbox", { name: "Maximum unique snapshots" })).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Multi-site" }));
    expect(await screen.findByRole("radiogroup", { name: "Multi-site mode" })).toBeInTheDocument();
    expect(router.state.location.search).toBe("?tab=multi-site");
    await user.click(screen.getByRole("tab", { name: "Basic" }));
    expect(router.state.location.search).toBe("");
  });

  it("reindexes a local repository of a package type with an index", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/local/helm-local/edit");
    await user.click(await screen.findByRole("button", { name: "Reindex" }));
    expect(await screen.findByText("Reindex of helm-local started.")).toBeInTheDocument();
    expect(state.reindexed).toEqual(["helm-local"]);
  });

  it("offers no reindex for package types without one", async () => {
    renderApp("/admin/repositories/local/libs-release-local/edit");
    await screen.findByRole("button", { name: "Save" });
    expect(screen.queryByRole("button", { name: "Reindex" })).not.toBeInTheDocument();
  });

  it("shows the save error from the server", async () => {
    server.use(http.post("*/artifactory/api/repositories/:key", () => HttpResponse.json({ errors: [{ status: 400, message: "Bad pattern" }] }, { status: 400 })));
    const user = userEvent.setup();
    renderApp("/admin/repositories/local/pypi-local/edit");
    await user.type(await screen.findByRole("textbox", { name: "Exclude patterns" }), "tmp/**");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Bad pattern");
  });

  it("has loading, not-found, error and other-class states", async () => {
    renderApp("/admin/repositories/local/nope/edit");
    expect(screen.getByRole("status")).toHaveTextContent("Loading");
    expect(await screen.findByText("Repository nope does not exist.")).toBeInTheDocument();
    expect(screen.getAllByRole("link", { name: /Back to repositories/ }).length).toBeGreaterThan(0);
  });

  it("offers a retry when the config cannot be read", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/repositories/:key", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "Storage down" }] }, { status: 500 }) : undefined,
      ),
    );
    const user = userEvent.setup();
    renderApp("/admin/repositories/local/pypi-local/edit");
    expect(await screen.findByRole("alert")).toHaveTextContent("Storage down");
    fail = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("button", { name: "Save" })).toBeInTheDocument();
  });


  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp("/admin/repositories/local/pypi-local/edit");
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
  });
});
