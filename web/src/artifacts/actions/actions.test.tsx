import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../../mocks/handlers";
import { mockRepos, toSummary } from "../../mocks/data";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";
import { createRepoAdapter } from "../adapter";
import { cleanTargetPath, itemActions, parentOf, targetRepositories, type ActionContext } from "./model";

const JAR = "org/acme/demo/1.2.0/demo-1.2.0.jar";
const details = () => screen.findByRole("region", { name: "Details" });
const toolbar = async (name: string) => within(await details()).findByRole("toolbar", { name: `Actions for ${name}` });

/**
 * Open the Actions menu with the keyboard (radix menus open on pointerdown,
 * which the file browser's resize handles cancel in jsdom) and choose `item`.
 */
async function choose(bar: HTMLElement, item: string) {
  const user = userEvent.setup();
  const trigger = within(bar).getByRole("button", { name: "Actions" });
  trigger.focus();
  await user.keyboard("{Enter}");
  const menu = await screen.findByRole("menu");
  const entry = within(menu).getByRole("menuitem", { name: item });
  entry.focus();
  await user.keyboard("{Enter}");
  return user;
}

const base: ActionContext = {
  cls: "local",
  path: "a/b",
  isFile: true,
  stored: true,
  isAdmin: false,
  multiArch: false,
  hasSubfolders: false,
};

describe("item actions model", () => {
  it("offers every action on a local file and nothing on a repository root", () => {
    expect(itemActions(base)).toEqual({ download: "file", copy: true, move: true, delete: "item", deleteVersions: false });
    expect(itemActions({ ...base, path: "" })).toEqual({ download: null, copy: false, move: false, delete: null, deleteVersions: false });
  });

  it("offers an archive and delete versions on folders with sub-folders", () => {
    expect(itemActions({ ...base, isFile: false, hasSubfolders: true })).toMatchObject({ download: "archive", deleteVersions: true });
    expect(itemActions({ ...base, cls: "federated", isFile: false })).toMatchObject({ download: "archive", move: true, deleteVersions: false });
  });

  it("keeps virtual and remote repositories read-only, except copying or evicting a cached remote file", () => {
    expect(itemActions({ ...base, cls: "virtual" })).toEqual({ download: "file", copy: false, move: false, delete: null, deleteVersions: false });
    expect(itemActions({ ...base, cls: "remote" })).toEqual({ download: "file", copy: true, move: false, delete: "item", deleteVersions: false });
    expect(itemActions({ ...base, cls: "remote", stored: false })).toMatchObject({ copy: false, delete: null });
    expect(itemActions({ ...base, cls: "remote", isFile: false })).toMatchObject({ download: null, delete: null });
  });

  it("deletes a multi-arch tag through the container API, for admins only", () => {
    expect(itemActions({ ...base, isFile: false, multiArch: true, isAdmin: true }).delete).toBe("docker");
    expect(itemActions({ ...base, isFile: false, multiArch: true }).delete).toBeNull();
  });

  it("lists writable targets, the same package type first, and cleans target paths", () => {
    const keys = targetRepositories(mockRepos.map(toSummary), "Maven").map((r) => r.key);
    expect(keys[0]).toBe("libs-release-local");
    expect(keys).toContain("libs-federated");
    expect(keys).not.toContain("npm-remote");
    expect(keys).not.toContain("libs-virtual");
    expect(cleanTargetPath(" /a//b/ ")).toEqual({ path: "a/b" });
    expect(cleanTargetPath("/").problem).toBe("required");
    expect(cleanTargetPath("a/../b").problem).toBe("invalid");
    expect(parentOf("a/b/c")).toBe("a/b");
    expect(parentOf("a")).toBe("");
  });

  it("gives the file browser a download URL for its context menu", () => {
    const adapter = createRepoAdapter(toSummary(mockRepos[0]), { uncached: "(not cached)", timeout: "timed out" });
    expect(adapter.capabilities.download).toBe(true);
    expect(adapter.capabilities.delete).toBe(false);
    expect(adapter.downloadUrl?.({ id: "x", name: "demo.jar", kind: "file", path: "/org/demo.jar" })).toBe(
      "/artifactory/libs-release-local/org/demo.jar",
    );
  });
});

describe("item actions", () => {
  it("downloads a file directly and a folder as a zip archive", async () => {
    const { unmount } = renderApp(`/artifacts/libs-release-local/${JAR}`);
    const link = within(await toolbar("demo-1.2.0.jar")).getByRole("link", { name: "Download" });
    expect(link).toHaveAttribute("href", `/artifactory/libs-release-local/${JAR}`);
    expect(link).toHaveAttribute("download", "demo-1.2.0.jar");
    unmount();

    renderApp("/artifacts/libs-release-local/org/acme/");
    const zip = within(await toolbar("acme")).getByRole("link", { name: "Download as zip" });
    expect(zip).toHaveAttribute("href", "/artifactory/api/archive/download/libs-release-local/org/acme?archiveType=zip");
  });

  it("offers only the download in a virtual repository, and nothing on a repository root", async () => {
    const { unmount } = renderApp("/artifacts/libs-virtual/org/acme/");
    const bar = await toolbar("acme");
    expect(within(bar).getByRole("link", { name: "Download as zip" })).toBeInTheDocument();
    expect(within(bar).queryByRole("button", { name: "Actions" })).not.toBeInTheDocument();
    unmount();

    renderApp("/artifacts/libs-release-local/");
    await within(await details()).findByText("Release builds");
    expect(screen.queryByRole("toolbar")).not.toBeInTheDocument();
  });

  it("previews a copy with a dry run, then copies to another repository", async () => {
    const { router } = renderApp(`/artifacts/libs-release-local/${JAR}`);
    const user = await choose(await toolbar("demo-1.2.0.jar"), "Copy…");
    const dialog = await screen.findByRole("dialog", { name: "Copy demo-1.2.0.jar" });
    const repo = await within(dialog).findByRole("combobox", { name: "Target repository" });
    expect(repo).toHaveValue("libs-release-local");
    expect(within(repo).getByRole("group", { name: "Maven repositories" })).toBeInTheDocument();
    await user.selectOptions(repo, "libs-federated");
    const path = within(dialog).getByRole("textbox", { name: "Target path" });
    await user.clear(path);
    await user.type(path, "/copies//demo.jar");
    await user.click(within(dialog).getByRole("switch", { name: "Suppress layout translation" }));
    await user.click(within(dialog).getByRole("button", { name: "Dry run" }));
    expect(await within(dialog).findByText(/Dry run for copying libs-release-local\/org.*to libs-federated\/copies\/demo.jar/)).toBeInTheDocument();
    expect(state.storage["libs-federated/copies/demo.jar"]).toBeUndefined();

    await user.click(within(dialog).getByRole("button", { name: "Copy" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(state.storage["libs-federated/copies/demo.jar"]?.size).toBe("4096");
    expect(state.storage[`libs-release-local/${JAR}`]).toBeDefined();
    expect(await screen.findByText(`Copied libs-release-local/${JAR} to libs-federated/copies/demo.jar.`)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/artifacts/libs-release-local/${JAR}`);
  });

  it("validates the target path and shows the server's refusal", async () => {
    server.use(
      http.post("*/artifactory/api/copy/*", () =>
        HttpResponse.json({ messages: [{ level: "ERROR", message: "No permission to deploy to libs-release-local" }] }, { status: 403 }),
      ),
    );
    renderApp(`/artifacts/libs-release-local/${JAR}`);
    const user = await choose(await toolbar("demo-1.2.0.jar"), "Copy…");
    const dialog = await screen.findByRole("dialog", { name: "Copy demo-1.2.0.jar" });
    const path = await within(dialog).findByRole("textbox", { name: "Target path" });
    await user.clear(path);
    await user.click(within(dialog).getByRole("button", { name: "Copy" }));
    expect(within(dialog).getByText("Enter a target path.")).toBeInTheDocument();
    await user.type(path, "x/../y");
    expect(within(dialog).getByText(/cannot contain/)).toBeInTheDocument();
    await user.clear(path);
    await user.type(path, "other/demo.jar{Enter}");
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("No permission to deploy to libs-release-local");
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("moves a folder and opens it at its new place", async () => {
    const { router } = renderApp("/artifacts/libs-release-local/org/acme/demo/");
    const user = await choose(await toolbar("demo"), "Move…");
    const dialog = await screen.findByRole("dialog", { name: "Move demo" });
    const path = await within(dialog).findByRole("textbox", { name: "Target path" });
    await user.clear(path);
    await user.type(path, "org/archive/demo{Enter}");
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/org/archive/demo/"));
    expect(state.storage["libs-release-local/org/archive/demo/1.2.0/demo-1.2.0.jar"]).toBeDefined();
    expect(state.storage[`libs-release-local/${JAR}`]).toBeUndefined();
    expect(state.storage["libs-release-local/org/acme"].children).toEqual([]);
    expect(await screen.findByText(/^Moved libs-release-local\/org\/acme\/demo to/)).toBeInTheDocument();
  });

  it("deletes a file after confirmation and opens its folder", async () => {
    const { router } = renderApp(`/artifacts/libs-release-local/${JAR}`);
    const user = await choose(await toolbar("demo-1.2.0.jar"), "Delete…");
    const dialog = await screen.findByRole("alertdialog", { name: "Delete demo-1.2.0.jar?" });
    expect(dialog).toHaveTextContent(`libs-release-local/${JAR} is deleted.`);
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/org/acme/demo/1.2.0/"));
    expect(state.storage[`libs-release-local/${JAR}`]).toBeUndefined();
    expect(await screen.findByText(`Deleted libs-release-local/${JAR}.`)).toBeInTheDocument();
  });

  it("keeps the delete confirmation open with the server's message on a refusal", async () => {
    server.use(http.delete("*/artifactory/libs-release-local/*", () => HttpResponse.json({ errors: [{ status: 403, message: "Not enough permissions to delete" }] }, { status: 403 })));
    renderApp(`/artifacts/libs-release-local/${JAR}`);
    const user = await choose(await toolbar("demo-1.2.0.jar"), "Delete…");
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Not enough permissions to delete");
    expect(state.storage[`libs-release-local/${JAR}`]).toBeDefined();
  });

  it("deletes chosen versions of a package", async () => {
    renderApp("/artifacts/pypi-local/requests/");
    const user = await choose(await toolbar("requests"), "Delete versions…");
    const dialog = await screen.findByRole("dialog", { name: "Delete versions of requests" });
    await user.click(within(dialog).getByRole("button", { name: "Delete selected (0)" }));
    expect(within(dialog).getByText("Choose at least one version.")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("checkbox", { name: "2.32.0" }));
    await user.click(within(dialog).getByRole("button", { name: "Delete selected (1)" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(state.storage["pypi-local/requests/2.32.0"]).toBeUndefined();
    expect(await screen.findByText("Deleted 1 version(s) of pypi-local/requests.")).toBeInTheDocument();
  });

  it("deletes a multi-arch tag with all its architectures after listing them", async () => {
    const { router } = renderApp("/artifacts/docker-local/app/multi/");
    const user = await choose(await toolbar("multi"), "Delete tag with all architectures…");
    const dialog = await screen.findByRole("alertdialog", { name: "Delete multi?" });
    const list = within(dialog).getByRole("list", { name: "Architectures" });
    expect(within(list).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["linux/amd64", "linux/arm64/v8"]);
    expect(dialog).toHaveTextContent("removes all 2 architectures");
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/docker-local/app/"));
    expect(state.storage["docker-local/app/multi"]).toBeUndefined();
  });

  it("hides the multi-arch tag delete from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/artifacts/docker-local/app/multi/");
    const bar = await toolbar("multi");
    const user = userEvent.setup();
    within(bar).getByRole("button", { name: "Actions" }).focus();
    await user.keyboard("{Enter}");
    const menu = await screen.findByRole("menu");
    expect(within(menu).getByRole("menuitem", { name: "Copy…" })).toBeInTheDocument();
    expect(within(menu).queryByRole("menuitem", { name: /Delete tag/ })).not.toBeInTheDocument();
    expect(within(menu).queryByRole("menuitem", { name: "Delete…" })).not.toBeInTheDocument();
  });

  it("offers copy and delete of a cached remote file, download only for an uncached one", async () => {
    const { unmount } = renderApp("/artifacts/npm-remote/lodash/lodash-4.17.21.tgz");
    const bar = await toolbar("lodash-4.17.21.tgz");
    expect(within(bar).getByRole("link", { name: "Download" })).toHaveAttribute("href", "/artifactory/npm-remote/lodash/lodash-4.17.21.tgz");
    expect(within(bar).getByRole("button", { name: "Actions" })).toBeInTheDocument();
    unmount();

    renderApp("/artifacts/npm-remote/lodash/lodash-4.17.20.tgz");
    const bar2 = await toolbar("lodash-4.17.20.tgz");
    expect(within(bar2).getByRole("link", { name: "Download" })).toBeInTheDocument();
    expect(within(bar2).queryByRole("button", { name: "Actions" })).not.toBeInTheDocument();
  });

  it("shows the actions in Dutch", async () => {
    renderApp(`/artifacts/libs-release-local/${JAR}`, "nl");
    const bar = await screen.findByRole("toolbar", { name: "Acties voor demo-1.2.0.jar" });
    expect(within(bar).getByRole("link", { name: "Downloaden" })).toBeInTheDocument();
    expect(within(bar).getByRole("button", { name: "Acties" })).toBeInTheDocument();
  });
});
