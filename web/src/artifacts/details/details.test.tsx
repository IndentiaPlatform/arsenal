import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../../mocks/handlers";
import { server } from "../../mocks/server";
import { renderApp } from "../../test/render";
import {
  antRegExp,
  checksumState,
  dependencySnippet,
  grantsForItem,
  mavenCoordinates,
  pathAllowed,
  sameArtifact,
  virtualsIncluding,
} from "./model";

const JAR = "/artifacts/libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar";
const details = () => screen.findByRole("region", { name: "Details" });
const tab = async (name: string) => within(await details()).findByRole("tab", { name });
/**
 * Tabs activate on focus. In jsdom the file browser's resize handles cancel
 * every pointerdown, so a click never reaches the tab's mousedown handler.
 */
const openTab = async (name: string) => {
  const el = await tab(name);
  el.focus();
  await waitFor(() => expect(el).toHaveAttribute("aria-selected", "true"));
};

describe("item details model", () => {
  it("matches Ant-style patterns", () => {
    expect(antRegExp("**").test("a/b/c")).toBe(true);
    expect(antRegExp("org/**").test("org/acme/x.jar")).toBe(true);
    expect(antRegExp("org/").test("org/acme")).toBe(true);
    expect(antRegExp("**/*.jar").test("x.jar")).toBe(true);
    expect(antRegExp("**/*.jar").test("a/b/x.jar")).toBe(true);
    expect(antRegExp("*.jar").test("a/x.jar")).toBe(false);
    expect(antRegExp("a?c").test("abc")).toBe(true);
    expect(antRegExp("a.c").test("abc")).toBe(false);
    expect(pathAllowed("com/internal/x", "**", "com/internal/**")).toBe(false);
    expect(pathAllowed("com/x", undefined, "com/internal/**, org/**")).toBe(true);
    expect(pathAllowed("org/x", "com/**")).toBe(false);
  });

  it("keeps the permission targets that cover an item", () => {
    const targets = [
      { name: "any", repo: { actions: ["read"], repositories: ["ANY"] } },
      { name: "locals", repo: { actions: ["write"], repositories: ["ANY LOCAL"], "include-patterns": ["org/**"] } },
      { name: "remotes", repo: { actions: ["read"], repositories: ["ANY REMOTE"] } },
      { name: "other", repo: { actions: ["read"], repositories: ["other"] } },
      { name: "excluded", repo: { actions: ["read"], repositories: ["libs"], "exclude-patterns": ["org/**"] } },
      { name: "builds-only", build: { actions: ["read"] } },
    ];
    expect(grantsForItem(targets, { key: "libs", cls: "federated" }, "org/a.jar").map((g) => g.target)).toEqual(["any", "locals"]);
    expect(grantsForItem(targets, { key: "npm", cls: "remote" }, "org/a").map((g) => g.target)).toEqual(["any", "remotes"]);
  });

  it("finds the virtual repositories that include an item", () => {
    const virtuals = [
      { key: "b-virtual", rclass: "virtual" as const, packageType: "maven", repositories: ["libs"] },
      { key: "a-virtual", rclass: "virtual" as const, packageType: "maven", repositories: ["libs"], excludesPattern: "com/**" },
      { key: "c-virtual", rclass: "virtual" as const, packageType: "maven", repositories: ["other"] },
    ];
    expect(virtualsIncluding(virtuals, "libs", "org/x")).toEqual(["a-virtual", "b-virtual"]);
    expect(virtualsIncluding(virtuals, "libs", "com/x")).toEqual(["b-virtual"]);
  });

  it("compares checksums", () => {
    expect(checksumState({ sha1: "AB" }, { sha1: "ab" })).toBe("match");
    expect(checksumState({ sha1: "ab", md5: "1" }, { md5: "2" })).toBe("mismatch");
    expect(checksumState({ sha1: "ab" }, { md5: "2" })).toBe("unknown");
    expect(checksumState({ sha1: "ab" }, undefined)).toBe("unknown");
  });

  it("derives Maven coordinates and dependency declarations", () => {
    expect(mavenCoordinates("npm", "org/a/1/a-1.jar")).toBeUndefined();
    expect(mavenCoordinates("maven", "a-1.jar")).toBeUndefined();
    expect(mavenCoordinates("maven", "org/a/1/a-1.jar.sha1")).toBeUndefined();
    expect(mavenCoordinates("maven", "org/a/1/b-1.jar")).toBeUndefined();
    const plain = mavenCoordinates("Maven", "org/acme/demo/1.2.0/demo-1.2.0.jar")!;
    expect(plain).toEqual({ group: "org.acme", artifact: "demo", version: "1.2.0", classifier: undefined, ext: "jar" });
    expect(dependencySnippet("maven", plain)).toContain("<groupId>org.acme</groupId>");
    expect(dependencySnippet("maven", plain)).not.toContain("<type>");
    expect(dependencySnippet("gradle", plain)).toBe("implementation 'org.acme:demo:1.2.0'");
    expect(dependencySnippet("ivy", plain)).toBe('<dependency org="org.acme" name="demo" rev="1.2.0" />');
    expect(dependencySnippet("sbt", plain)).toBe('libraryDependencies += "org.acme" % "demo" % "1.2.0"');
    const sources = mavenCoordinates("gradle", "org/acme/demo/1.2.0/demo-1.2.0-sources.zip")!;
    expect(dependencySnippet("maven", sources)).toContain("<classifier>sources</classifier>");
    expect(dependencySnippet("maven", sources)).toContain("<type>zip</type>");
    expect(dependencySnippet("gradle", sources)).toBe("implementation 'org.acme:demo:1.2.0:sources@zip'");
    expect(dependencySnippet("ivy", sources)).toContain('m:classifier="sources"');
    expect(dependencySnippet("sbt", sources)).toContain('classifier "sources"');
  });

  it("recognises a build artifact URI", () => {
    expect(sameArtifact("http://h/artifactory/libs/org/a%20b.jar", "libs", "org/a b.jar")).toBe(true);
    expect(sameArtifact("http://h/artifactory/libs2/org/a.jar", "libs", "org/a.jar")).toBe(false);
  });
});

describe("item details tabs", () => {
  it("shows the General tab with statistics, virtual repositories, checksums and the dependency declaration", async () => {
    const user = userEvent.setup();
    renderApp(JAR);
    const pane = await details();
    expect(await tab("General")).toHaveAttribute("aria-selected", "true");
    expect(await within(pane).findByText("4 KB")).toBeInTheDocument();
    expect(within(pane).getAllByText("ci-bot")).toHaveLength(2);
    expect(await within(pane).findByText("42")).toBeInTheDocument();
    expect(within(pane).getByText("dev")).toBeInTheDocument();

    const virtuals = within(pane).getByRole("region", { name: "Included in virtual repositories" });
    expect(await within(virtuals).findByText("libs-virtual")).toBeInTheDocument();

    const sums = within(pane).getByRole("region", { name: "Checksums" });
    expect(within(sums).getByText("c3ab8ff13720e8ad9047dd39466b3c8974e592c2fa383d4a3960714caef0c4f2")).toBeInTheDocument();
    expect(within(sums).getByText("Checksums match")).toBeInTheDocument();
    expect(within(sums).queryByRole("button", { name: "Calculate SHA-256" })).not.toBeInTheDocument();
    const writes: string[] = [];
    navigator.clipboard.writeText = async (v: string) => void writes.push(v);
    await user.click(within(sums).getByRole("button", { name: "Copy SHA-1" }));
    expect(writes).toEqual(["8843d7f92416211de9ebb963ff4ce28125932878"]);

    const dep = within(pane).getByRole("region", { name: "Dependency declaration" });
    expect(within(dep).getByText(/<artifactId>demo<\/artifactId>/)).toBeInTheDocument();
    within(dep).getByRole("tab", { name: "Gradle" }).focus();
    expect(await within(dep).findByText("implementation 'org.acme:demo:1.2.0'")).toBeInTheDocument();
  });

  it("flags a checksum mismatch and lets an admin calculate the SHA-256", async () => {
    const user = userEvent.setup();
    renderApp("/artifacts/libs-release-local/com/example-1.0.jar");
    const pane = await details();
    const sums = await within(pane).findByRole("region", { name: "Checksums" });
    expect(within(sums).getByText("Checksum mismatch")).toBeInTheDocument();
    expect(within(sums).getByText("Not calculated")).toBeInTheDocument();
    // Not a Maven layout: no dependency declaration; nothing downloaded yet.
    expect(within(pane).queryByRole("region", { name: "Dependency declaration" })).not.toBeInTheDocument();
    expect(await within(pane).findByText("Downloads")).toBeInTheDocument();
    await user.click(within(sums).getByRole("button", { name: "Calculate SHA-256" }));
    expect(await within(pane).findByText("a".repeat(64))).toBeInTheDocument();
    expect(state.sha256["libs-release-local/com/example-1.0.jar"]).toBeDefined();
  });

  it("shows an error when the SHA-256 cannot be calculated", async () => {
    server.use(
      http.post("*/artifactory/api/checksum/sha256", () =>
        HttpResponse.json({ errors: [{ status: 403, message: "Not allowed" }] }, { status: 403 }),
      ),
    );
    const user = userEvent.setup();
    renderApp("/artifacts/libs-release-local/com/example-1.0.jar");
    const sums = await within(await details()).findByRole("region", { name: "Checksums" });
    await user.click(within(sums).getByRole("button", { name: "Calculate SHA-256" }));
    expect(await within(await details()).findByText("Not allowed")).toBeInTheDocument();
  });

  it("hides admin-only parts from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/artifacts/libs-release-local/com/example-1.0.jar");
    const pane = await details();
    const sums = await within(pane).findByRole("region", { name: "Checksums" });
    expect(within(sums).queryByRole("button", { name: "Calculate SHA-256" })).not.toBeInTheDocument();
    expect(await tab("Builds")).toBeInTheDocument();
    expect(within(pane).queryByRole("tab", { name: "Effective permissions" })).not.toBeInTheDocument();
  });

  it("shows a folder's general facts without checksums or builds", async () => {
    renderApp("/artifacts/libs-release-local/com/?details=1");
    const pane = await details();
    expect(await tab("General")).toBeInTheDocument();
    expect(within(pane).queryByRole("tab", { name: "Builds" })).not.toBeInTheDocument();
    expect(within(pane).queryByRole("region", { name: "Checksums" })).not.toBeInTheDocument();
    expect(await within(pane).findByText("libs-virtual")).toBeInTheDocument();
  });

  it("says when no virtual repository includes the item", async () => {
    renderApp("/artifacts/libs-federated/release.zip");
    expect(await within(await details()).findByText("No virtual repository includes this item.")).toBeInTheDocument();
  });

  it("says when the virtual repositories cannot be loaded", async () => {
    server.use(
      http.get("*/artifactory/api/repositories", ({ request }) =>
        new URL(request.url).searchParams.get("type") === "virtual"
          ? HttpResponse.json({ errors: [{ status: 500, message: "x" }] }, { status: 500 })
          : undefined,
      ),
    );
    renderApp("/artifacts/libs-federated/release.zip");
    expect(await within(await details()).findByText("The virtual repositories could not be loaded.")).toBeInTheDocument();
  });

  it("lists the effective permissions of the signed-in user and of another principal", async () => {
    const user = userEvent.setup();
    renderApp(JAR);
    await openTab("Effective permissions");
    const panel = await within(await details()).findByRole("region", { name: "Effective permissions" });
    expect(within(panel).getByText("Permissions of user admin")).toBeInTheDocument();
    expect(await within(panel).findByRole("cell", { name: "release-admins" })).toBeInTheDocument();
    expect(within(panel).getByRole("cell", { name: "readers" })).toBeInTheDocument();
    expect(within(panel).getByText("manage")).toBeInTheDocument();

    const name = within(panel).getByRole("textbox", { name: "Name" });
    name.focus();
    await user.clear(name);
    await user.type(name, "dev", { skipClick: true });
    await user.click(within(panel).getByRole("button", { name: "Show permissions" }));
    expect(await within(panel).findByRole("cell", { name: "acme-deployers" })).toBeInTheDocument();
    expect(within(panel).queryByRole("cell", { name: "npm-cache" })).not.toBeInTheDocument();
    expect(within(panel).queryByRole("cell", { name: "release-admins" })).not.toBeInTheDocument();

    await user.selectOptions(within(panel).getByRole("combobox", { name: "Principal" }), "group");
    name.focus();
    await user.clear(name);
    await user.type(name, "readers{Enter}", { skipClick: true });
    expect(await within(panel).findByText("Permissions of group readers")).toBeInTheDocument();
    expect(await within(panel).findByRole("cell", { name: "readers" })).toBeInTheDocument();
  });

  it("says when no target covers the item and shows lookup errors", async () => {
    const user = userEvent.setup();
    renderApp("/artifacts/libs-federated/release.zip");
    await openTab("Effective permissions");
    const panel = await within(await details()).findByRole("region", { name: "Effective permissions" });
    expect(await within(panel).findByRole("cell", { name: "readers" })).toBeInTheDocument();
    const name = within(panel).getByRole("textbox", { name: "Name" });
    name.focus();
    await user.clear(name);
    await user.type(name, "anonymous{Enter}", { skipClick: true });
    expect(await within(panel).findByText("No permission target gives anonymous access to this item.")).toBeInTheDocument();
    name.focus();
    await user.clear(name);
    await user.type(name, "ghost{Enter}", { skipClick: true });
    expect(await within(panel).findByText("User ghost not found")).toBeInTheDocument();
    expect(within(panel).getByRole("button", { name: "Retry" })).toBeInTheDocument();
  });

  it("lists the builds whose latest run deployed the file", async () => {
    renderApp(`${JAR}?project=alpha`);
    await openTab("Builds");
    const panel = await within(await details()).findByRole("region", { name: "Builds" });
    const link = await within(panel).findByRole("link", { name: "arsenal-backend" });
    expect(link).toHaveAttribute("href", "/builds/arsenal-backend?project=alpha");
    // `nightly` also deployed it but belongs to no project.
    expect(within(panel).queryByRole("link", { name: "nightly" })).not.toBeInTheDocument();
  });

  it("says when no build deployed the file, and shows build errors with retry", async () => {
    const user = userEvent.setup();
    let fail = true;
    server.use(
      http.get("*/artifactory/api/build", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "builds down" }] }, { status: 500 }) : undefined,
      ),
    );
    renderApp("/artifacts/libs-release-local/com/example-1.0.jar");
    await openTab("Builds");
    const panel = await within(await details()).findByRole("region", { name: "Builds" });
    expect(await within(panel).findByText("builds down")).toBeInTheDocument();
    fail = false;
    await user.click(within(panel).getByRole("button", { name: "Retry" }));
    expect(await within(panel).findByText("No build's latest run deployed this file.")).toBeInTheDocument();
  });

  it("supports the keyboard between tabs", async () => {
    const user = userEvent.setup();
    renderApp(JAR);
    (await tab("General")).focus();
    await user.keyboard("{ArrowRight}");
    await waitFor(() => expect(screen.getByRole("tab", { name: "Properties" })).toHaveAttribute("aria-selected", "true"));
    await user.keyboard("{ArrowRight}");
    await waitFor(() => expect(screen.getByRole("tab", { name: "Effective permissions" })).toHaveAttribute("aria-selected", "true"));
  });

  it("renders Dutch tab labels", async () => {
    renderApp(JAR, "nl");
    expect(await within(await screen.findByRole("region", { name: "Details" })).findByRole("tab", { name: "Algemeen" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Effectieve rechten" })).toBeInTheDocument();
  });
});
