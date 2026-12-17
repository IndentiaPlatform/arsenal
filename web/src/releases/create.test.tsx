import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { createBody, isItemsQuery, nameProblem, parsePaths, runModules, runsFromQuery, selectionReady, toggled, type Draft } from "./createModel";

const draft = (over: Partial<Draft> = {}): Draft => ({
  name: " app ",
  version: " 1.0 ",
  source: "builds",
  runs: [],
  includeDependencies: false,
  versions: [],
  artifactMode: "paths",
  paths: "",
  aql: "",
  ...over,
});

describe("create release bundle model", () => {
  it("checks names and versions", () => {
    expect(nameProblem("", 10)).toBe("required");
    expect(nameProblem("  ", 10)).toBe("required");
    expect(nameProblem("a".repeat(11), 10)).toBe("length");
    expect(nameProblem("-app", 10)).toBe("chars");
    expect(nameProblem("my app", 10)).toBe("chars");
    expect(nameProblem("app_1.2:x-y", 20)).toBeUndefined();
  });

  it("reads runs from a builds-page link and toggles picks in order", () => {
    expect(runsFromQuery("app", "2, 1,2,")).toEqual([
      { name: "app", number: "2" },
      { name: "app", number: "1" },
    ]);
    expect(runsFromQuery(null, "1")).toEqual([]);
    const id = (n: number) => String(n);
    expect(toggled([1, 2], [2, 3], true, id)).toEqual([1, 2, 3]);
    expect(toggled([1, 2, 3], [1, 3], false, id)).toEqual([2]);
  });

  it("parses artifact paths and AQL queries", () => {
    expect(parsePaths("/libs/a/b.jar\n\nlibs/a/b.jar\nlibs\nlibs/a/*.jar\nlibs/dir/")).toEqual({
      paths: ["libs/a/b.jar"],
      invalid: ["libs", "libs/a/*.jar", "libs/dir/"],
    });
    expect(isItemsQuery(' items.find({"repo":"x"})')).toBe(true);
    expect(isItemsQuery("builds.find()")).toBe(false);
  });

  it("builds the request body of every source", () => {
    const runs = [{ name: "b", number: "1" }];
    expect(createBody(draft({ runs, includeDependencies: true }), "alpha")).toEqual({
      release_bundle_name: "app",
      release_bundle_version: "1.0",
      source_type: "builds",
      source: { builds: [{ build_name: "b", build_number: "1", include_dependencies: true, build_repository: "alpha-build-info" }] },
    });
    expect(createBody(draft({ runs }))).toMatchObject({ source: { builds: [{ build_name: "b", build_number: "1", include_dependencies: false }] } });
    expect(createBody(draft({ source: "release_bundles", versions: [{ name: "x", version: "2", repository: "rb" }] }), "alpha").source).toEqual({
      release_bundles: [{ release_bundle_name: "x", release_bundle_version: "2", project_key: "alpha", repository_key: "rb" }],
    });
    expect(createBody(draft({ source: "artifacts", paths: "libs/a.jar\nlibs/a.jar" })).source).toEqual({ artifacts: [{ path: "libs/a.jar" }] });
    expect(createBody(draft({ source: "artifacts", artifactMode: "aql", aql: " items.find() " }))).toMatchObject({ source_type: "aql", source: { aql: "items.find()" } });
  });

  it("knows when the selection is ready and which files a run brings", () => {
    expect(selectionReady(draft())).toBe(false);
    expect(selectionReady(draft({ runs: [{ name: "b", number: "1" }] }))).toBe(true);
    expect(selectionReady(draft({ source: "release_bundles" }))).toBe(false);
    expect(selectionReady(draft({ source: "artifacts", paths: "libs/a.jar\nbad" }))).toBe(false);
    expect(selectionReady(draft({ source: "artifacts", paths: "libs/a.jar" }))).toBe(true);
    expect(selectionReady(draft({ source: "artifacts", artifactMode: "aql", aql: "items.find()" }))).toBe(true);
    const info = { modules: [{ artifacts: [{ name: "a.jar" }], dependencies: [{ id: "dep:1" }] }] };
    expect(runModules(info, false)).toEqual([{ id: "module-1", artifacts: ["a.jar"], dependencies: [] }]);
    expect(runModules(info, true)[0].dependencies).toEqual(["dep:1"]);
  });
});

const cont = () => screen.getByRole("button", { name: "Continue" });

async function fillDetails(user: ReturnType<typeof userEvent.setup>, name: string | undefined, version: string) {
  if (name !== undefined) await user.type(await screen.findByRole("textbox", { name: "Name" }), name);
  await user.type(screen.getByRole("textbox", { name: "Version" }), version);
  await waitFor(() => expect(cont()).toBeEnabled());
}

describe("create release bundle wizard", () => {
  it("creates a version from build runs picked on the builds pages", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/release-bundles/new?source=builds&build=arsenal-backend&numbers=42&project=alpha");
    expect(await screen.findByRole("heading", { name: "New release bundle" })).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Project" })).toHaveValue("alpha");
    expect(screen.getByRole("radio", { name: "From builds" })).toBeChecked();
    expect(cont()).toBeDisabled();
    await fillDetails(user, "backend-release", "1.0.0");
    await user.selectOptions(screen.getByRole("combobox", { name: "Signing key" }), "release-gpg");
    await user.click(cont());

    expect(await screen.findByRole("checkbox", { name: "Select 42" })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Select 41" })).not.toBeChecked();
    expect(within(screen.getByRole("region", { name: "Selected runs" })).getByText("arsenal-backend #42")).toBeInTheDocument();
    await user.click(screen.getByRole("checkbox", { name: "Include dependencies" }));
    await user.click(cont());

    expect(await screen.findByText("org.acme:demo:1.2.0")).toBeInTheDocument();
    expect(screen.getByText("demo-1.2.0.jar")).toBeInTheDocument();
    expect(screen.getByText("com.example:lib:2.0")).toBeInTheDocument();
    expect(screen.getByText("release-gpg")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Create" }));

    await waitFor(() => expect(router.state.location.pathname).toBe("/release-bundles/backend-release"));
    expect(router.state.location.search).toBe("?project=alpha");
    expect(state.bundleCalls).toEqual(["create:backend-release/1.0.0:builds:alpha:key=release-gpg"]);
    expect(state.lastBundleRequest?.source.builds).toEqual([
      { build_name: "arsenal-backend", build_number: "42", include_dependencies: true, build_repository: "alpha-build-info" },
    ]);
    expect(await screen.findByText(/Version 1.0.0 is being created/)).toBeInTheDocument();
    // The row re-renders once the latest version arrives, so wait for the settled table.
    await waitFor(() => expect(screen.getByRole("link", { name: "1.0.0" })).toBeInTheDocument());
  });

  it("picks a build and its runs by keyboard and mouse", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles/new");
    await fillDetails(user, "nightly-bundle", "1");
    await user.click(cont());
    expect(screen.getByText("Choose a build to see its runs.")).toBeInTheDocument();
    expect(cont()).toBeDisabled();
    const box = screen.getByRole("combobox", { name: "Build" });
    await waitFor(() => expect(box).toBeEnabled());
    await user.click(box);
    await user.click(await screen.findByRole("option", { name: "nightly" }));
    await user.click(await screen.findByRole("checkbox", { name: "Select all" }));
    expect(screen.getByText("Selected runs")).toHaveTextContent("(2)");
    await user.click(screen.getByRole("button", { name: "Remove nightly #2026.11.20" }));
    expect(screen.getByRole("checkbox", { name: "Select all" })).toHaveAttribute("data-state", "indeterminate");
    expect(cont()).toBeEnabled();
  });

  it("blocks a version the bundle already has and keeps the name of an existing bundle", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles/new?source=builds&name=arsenal-release&project=alpha");
    expect(await screen.findByRole("heading", { name: "New version of arsenal-release" })).toBeInTheDocument();
    const name = screen.getByRole("textbox", { name: "Name" });
    expect(name).toHaveValue("arsenal-release");
    expect(name).toHaveAttribute("readonly");
    await user.type(screen.getByRole("textbox", { name: "Version" }), "1.2.0");
    expect(await screen.findByText("arsenal-release already has version 1.2.0")).toBeInTheDocument();
    expect(cont()).toBeDisabled();
    await user.type(screen.getByRole("textbox", { name: "Version" }), "-b");
    await waitFor(() => expect(cont()).toBeEnabled());
    expect(screen.getByRole("link", { name: "Back to arsenal-release" })).toBeInTheDocument();
  });

  it("says what is wrong with the name and version", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles/new");
    const name = await screen.findByRole("textbox", { name: "Name" });
    await user.click(name);
    await user.tab();
    expect(await screen.findByText("Required")).toBeInTheDocument();
    await user.type(name, "bad name");
    expect(await screen.findByText(/Use letters, digits/)).toBeInTheDocument();
    expect(name).toHaveAttribute("aria-invalid", "true");
  });

  it("aggregates completed versions of another release bundle", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/release-bundles/new?source=release_bundles");
    await fillDetails(user, "suite", "1");
    await user.click(cont());
    await user.type(screen.getByRole("textbox", { name: "Release bundle" }), "nope");
    expect(await screen.findByText("Release bundle nope was not found")).toBeInTheDocument();
    await user.clear(screen.getByRole("textbox", { name: "Release bundle" }));
    await user.type(screen.getByRole("textbox", { name: "Release bundle" }), "platform");
    expect(await screen.findByRole("checkbox", { name: "Select 7.0.1" })).toBeDisabled();
    await user.click(screen.getByRole("checkbox", { name: "Select 7.0.0" }));
    await user.click(cont());
    expect(await screen.findByText("7.0.0")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Create" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/release-bundles/suite"));
    expect(state.lastBundleRequest).toMatchObject({
      source_type: "release_bundles",
      source: { release_bundles: [{ release_bundle_name: "platform", release_bundle_version: "7.0.0", repository_key: "release-bundles-v2" }] },
    });
  });

  it("takes artifacts as a path list or an AQL query", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles/new?source=artifacts");
    await fillDetails(user, "files", "1");
    await user.click(cont());
    const paths = screen.getByRole("textbox", { name: "Artifact paths" });
    await user.type(paths, "libs-release-local/a.jar{Enter}libs-release-local/*.jar");
    expect(screen.getByText(/Not a file path/)).toHaveTextContent("libs-release-local/*.jar");
    expect(cont()).toBeDisabled();
    await user.click(screen.getByRole("radio", { name: "AQL query" }));
    await user.type(screen.getByRole("textbox", { name: "AQL query" }), "items.find{(}{)}");
    await user.click(cont());
    expect(await screen.findByText("items.find()")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Create" }));
    await waitFor(() => expect(state.bundleCalls).toEqual(["create:files/1:aql"]));
  });

  it("switches the source from the details step and shows a refusal in the wizard", async () => {
    const user = userEvent.setup();
    server.use(http.post("*/lifecycle/api/v2/release_bundle", () => HttpResponse.json({ errors: [{ status: 403, message: "No permission to create release bundles" }] }, { status: 403 })));
    const { router } = renderApp("/release-bundles/new?source=builds");
    await fillDetails(user, "x", "1");
    await user.click(screen.getByRole("radio", { name: "From artifacts" }));
    await waitFor(() => expect(router.state.location.search).toBe("?source=artifacts"));
    // The wizard keeps what was typed when the source changes.
    expect(screen.getByRole("textbox", { name: "Version" })).toHaveValue("1");
    await user.click(cont());
    await user.type(screen.getByRole("textbox", { name: "Artifact paths" }), "libs/a.jar");
    await user.click(cont());
    await user.click(await screen.findByRole("button", { name: "Create" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("No permission to create release bundles");
    expect(router.state.location.pathname).toBe("/release-bundles/new");
  });

  it("shows error and empty states of the lists it reads", async () => {
    const user = userEvent.setup();
    state.brokenKeys = true;
    state.brokenBuilds = ["list:"];
    renderApp("/release-bundles/new");
    expect(await screen.findByText(/Key pairs could not be loaded/)).toBeInTheDocument();
    state.brokenKeys = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("option", { name: "release-rsa (RSA)" })).toBeInTheDocument();
    await fillDetails(user, "x", "1");
    await user.click(cont());
    expect(await screen.findByText("Build list unavailable")).toBeInTheDocument();
    state.brokenBuilds = [];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("combobox", { name: "Build" })).toBeInTheDocument();
  });

  it("says when a project has no builds and when a run's modules do not load", async () => {
    const user = userEvent.setup();
    state.keyPairs = [];
    renderApp("/release-bundles/new?project=gamma");
    expect(await screen.findByText(/No key pairs are set up/)).toBeInTheDocument();
    await fillDetails(user, "x", "1");
    await user.click(cont());
    expect(await screen.findByText("Project gamma has no builds yet.")).toBeInTheDocument();
  });

  it("marks a run whose modules could not be loaded", async () => {
    const user = userEvent.setup();
    state.brokenBuilds = ["run:nightly/2026.11.21"];
    renderApp("/release-bundles/new?source=builds&build=nightly&numbers=2026.11.21");
    await fillDetails(user, "x", "1");
    await user.click(cont());
    await user.click(cont());
    expect(await screen.findByText(/The modules of nightly #2026.11.21 could not be loaded/)).toBeInTheDocument();
    expect(screen.getByText("Unavailable")).toBeInTheDocument();
  });

  it("is open to non-admins and reachable from a build run", async () => {
    const user = userEvent.setup();
    state.isAdmin = false;
    const { router } = renderApp("/builds/arsenal-backend/42?project=alpha");
    await user.click(await screen.findByRole("link", { name: "Create release bundle" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/release-bundles/new"));
    expect(router.state.location.search).toBe("?source=builds&build=arsenal-backend&numbers=42&project=alpha");
    expect(await screen.findByRole("heading", { name: "New release bundle" })).toBeInTheDocument();
  });

  it("shows the wizard in Dutch", async () => {
    renderApp("/release-bundles/new", "nl");
    expect(await screen.findByRole("heading", { name: "Nieuwe releasebundel" })).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Stappen" })).toBeInTheDocument();
  });
});
