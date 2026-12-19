import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import type { AqlItem, RepositorySummary } from "../api";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { coordinatesOf, groupPackages } from "../mocks/packages";
import {
  commonFolder,
  compareVersions,
  gaOf,
  parseSkill,
  readmeFile,
  safeHttpUrl,
  versionBuilds,
  versionUrl,
  type PackageFile,
} from "./model";

const file = (over: Partial<PackageFile>): PackageFile => ({ repo: "r", path: "a/1/a.zip", name: "a.zip", size: 1, props: {}, ...over });
const table = async (name: string) => within(await screen.findByRole("region", { name })).findByRole("table");
const rowNames = async (name: string) =>
  within(await table(name))
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[0].textContent);

// The server indexes packages (`storage_ext/packages.rs`); the mock backend
// applies the same rules, checked here.
describe("packages model", () => {
  it("maps files to package coordinates by package type", () => {
    expect(coordinatesOf("Maven", "org/acme/demo/1.2.0/demo-1.2.0.jar")).toEqual({ name: "org.acme:demo", version: "1.2.0" });
    expect(coordinatesOf("maven", "org/acme/demo/maven-metadata.xml")).toBeUndefined();
    expect(coordinatesOf("maven", "org/acme/demo/1.2.0/demo-1.2.0.jar.sha1")).toBeUndefined();
    expect(coordinatesOf("maven", "com/example-1.0.jar")).toBeUndefined();
    expect(coordinatesOf("npm", "lodash/lodash-4.17.21.tgz")).toEqual({ name: "lodash", version: "4.17.21" });
    expect(coordinatesOf("npm", "@scope/pkg/-/pkg-1.0.0-beta.1.tgz")).toEqual({ name: "@scope/pkg", version: "1.0.0-beta.1" });
    expect(coordinatesOf("npm", "x/-/x-1.tgz", { "npm.name": ["real"], "npm.version": ["2.0.0"] })).toEqual({ name: "real", version: "2.0.0" });
    expect(coordinatesOf("Pypi", "requests/2.32.0/requests-2.32.0.tar.gz")).toEqual({ name: "requests", version: "2.32.0" });
    expect(coordinatesOf("pypi", "misc/notes.txt")).toBeUndefined();
    expect(coordinatesOf("Docker", "app/1.0/manifest.json")).toEqual({ name: "app", version: "1.0" });
    expect(coordinatesOf("docker", "team/app/2.0/list.manifest.json")).toEqual({ name: "team/app", version: "2.0" });
    expect(coordinatesOf("docker", "app/1.0/sha256__abc")).toBeUndefined();
    expect(coordinatesOf("docker", "app/sha256:abc/manifest.json")).toBeUndefined();
    expect(coordinatesOf("helm", "demo-0.3.0.tgz")).toEqual({ name: "demo", version: "0.3.0" });
    expect(coordinatesOf("helm", "index.yaml")).toBeUndefined();
    expect(coordinatesOf("debian", "pool/hello_1.0_amd64.deb")).toEqual({ name: "hello", version: "1.0" });
    expect(coordinatesOf("cran", "src/contrib/mypkg_1.0.tar.gz")).toEqual({ name: "mypkg", version: "1.0" });
    expect(coordinatesOf("conda", "noarch/my-tool-1.0-py_0.tar.bz2")).toEqual({ name: "my-tool", version: "1.0" });
    expect(coordinatesOf("conda", "noarch/repodata.json")).toBeUndefined();
    expect(coordinatesOf("generic", "pdf-tools/1.0.0/SKILL.md")).toEqual({ name: "pdf-tools", version: "1.0.0" });
    expect(coordinatesOf("generic", "tool-2.1.zip")).toEqual({ name: "tool", version: "2.1" });
    expect(coordinatesOf("generic", "release.zip")).toBeUndefined();
    expect(coordinatesOf("generic", "")).toBeUndefined();
  });

  it("orders versions numerically, a pre-release before its release", () => {
    const sorted = ["1.9", "1.10", "1.0-rc1", "1.0", "0.9.0", "2"].sort(compareVersions);
    expect(sorted).toEqual(["0.9.0", "1.0-rc1", "1.0", "1.9", "1.10", "2"]);
    expect(compareVersions("1.0", "1.0")).toBe(0);
    expect(compareVersions("1.0.1", "1.0")).toBe(1);
    expect(compareVersions("1.0-rc1", "1.0-rc2")).toBe(-1);
  });

  it("groups the mock storage into packages and versions, remotes through their cache", () => {
    const repos: RepositorySummary[] = [
      { key: "m", type: "LOCAL", packageType: "Maven" },
      { key: "n", type: "REMOTE", packageType: "Npm" },
      { key: "v", type: "VIRTUAL", packageType: "Maven" },
    ];
    const items: AqlItem[] = [
      { repo: "m", path: "a/b/1.0", name: "b-1.0.jar", size: 10, modified: "2026-01-01T00:00:00Z" },
      { repo: "m", path: "a/b/1.0", name: "b-1.0.pom", size: 2, modified: "2026-01-02T00:00:00Z" },
      { repo: "m", path: "a/b/1.10", name: "b-1.10.jar", size: 5, modified: "2026-02-01T00:00:00Z", properties: [{ key: "build.name", value: "x" }] },
      { repo: "n-cache", path: "z", name: "z-3.0.0.tgz", size: 1 },
      { repo: "v", path: "a/b/9", name: "b-9.jar" },
      { repo: "m", path: ".", name: "loose.txt" },
    ];
    const pkgs = groupPackages(items, repos);
    expect(pkgs.map((p) => [p.name, p.type, p.latest, p.versions.length, p.repos])).toEqual([
      ["a:b", "maven", "1.10", 2, ["m"]],
      ["z", "npm", "3.0.0", 1, ["n"]],
    ]);
    const ab = pkgs[0];
    expect(ab.modified).toBe("2026-02-01T00:00:00Z");
    expect(ab.versions[1]).toMatchObject({ version: "1.0", size: 12, modified: "2026-01-02T00:00:00Z", skill: false });
    expect(ab.versions[0].files[0].props).toEqual({ "build.name": ["x"] });
  });

  it("parses SKILL.md front matter, lists included", () => {
    const s = parseSkill("---\nname: pdf\ndescription: 'Does PDFs'\nallowed-tools:\n  - Read\n  - Bash\n---\n# Body\n");
    expect(s.fields).toEqual([
      { key: "name", value: "pdf" },
      { key: "description", value: "Does PDFs" },
      { key: "allowed-tools", value: "Read, Bash" },
    ]);
    expect(s.body).toBe("# Body\n");
    expect(parseSkill("# no front matter")).toEqual({ fields: [], body: "# no front matter" });
  });

  it("finds readmes, build runs, safe links and shared folders", () => {
    expect(readmeFile([file({ name: "SKILL.md" }), file({ name: "README.md" })])?.name).toBe("README.md");
    expect(readmeFile([file({ name: "SKILL.md" })])?.name).toBe("SKILL.md");
    expect(readmeFile([file({ name: "a.jar" })])).toBeUndefined();
    const runs = versionBuilds([
      file({ props: { "build.name": ["ci"], "build.number": ["2"], "build.timestamp": ["1000"], "build.url": ["javascript:alert(1)"] } }),
      file({ props: { "build.name": ["ci"], "build.number": ["2"] } }),
      file({ props: { "build.name": ["ci"], "build.number": ["3"], "build.timestamp": ["2000"], "build.url": ["https://ci.test/3"] } }),
      file({ props: { "build.name": ["ci"] } }),
    ]);
    expect(runs).toEqual([
      { name: "ci", number: "3", files: 1, started: new Date(2000).toISOString(), ciUrl: "https://ci.test/3" },
      { name: "ci", number: "2", files: 2, started: new Date(1000).toISOString() },
    ]);
    expect(safeHttpUrl("ftp://x")).toBeUndefined();
    expect(safeHttpUrl("not a url")).toBeUndefined();
    expect(commonFolder(["a/b/1/x.jar", "a/b/1/y.pom"])).toBe("a/b/1");
    expect(commonFolder(["a/1/x", "a/2/y"])).toBe("a");
    expect(commonFolder([])).toBe("");
    expect(gaOf("org.acme:demo")).toEqual({ g: "org.acme", a: "demo" });
    expect(gaOf("lodash")).toBeUndefined();
    expect(versionUrl("npm", "@s/p", "1.0")).toBe("/packages/npm/%40s%2Fp/1.0");
  });
});

describe("packages list page", () => {
  it("lists packages across repositories by name with type, latest version and count", async () => {
    renderApp("/packages");
    expect(await screen.findByRole("heading", { name: "Packages", level: 1 })).toBeInTheDocument();
    const names = await rowNames("Packages");
    expect(names).toEqual(["app", "broken", "demo", "hello", "lodash", "mypkg", "org.acme:demo", "pdf-toolsSkill", "requests", "tool"]);
    const t = await table("Packages");
    const app = within(t).getByRole("row", { name: /^app/ });
    expect(within(app).getAllByRole("cell").map((c) => c.textContent)).toEqual(
      expect.arrayContaining(["Docker", "multi", "2", "docker-local"]),
    );
    expect(within(t).getByRole("link", { name: "lodash" })).toHaveAttribute("href", "/packages/npm/lodash");
    expect(screen.getByText("10 packages")).toBeInTheDocument();
  });

  it("filters by name from the URL (header package search) and clears", async () => {
    const user = userEvent.setup();
    renderApp("/packages?q=demo");
    expect(await rowNames("Packages")).toEqual(["demo", "org.acme:demo"]);
    expect(screen.getByText("2 of 10 packages")).toBeInTheDocument();
    const box = screen.getByRole("textbox", { name: "Filter packages" });
    await user.clear(box);
    await user.type(box, "nothing-like-this");
    expect(await screen.findByText("No package matches the filters")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear filters" }));
    expect(await rowNames("Packages")).toHaveLength(10);
  });

  it("filters by package type and repository from the URL", async () => {
    renderApp("/packages?type=helm");
    expect(await rowNames("Packages")).toEqual(["demo"]);
  });

  it("filters by repository", async () => {
    renderApp("/packages?repo=skills-local");
    expect(await rowNames("Packages")).toEqual(["pdf-toolsSkill"]);
  });

  it("asks the server for one page at a time and pages on", async () => {
    const asked: string[] = [];
    server.use(
      http.get("*/artifactory/api/v1/packages/index", ({ request }) => {
        const p = new URL(request.url).searchParams;
        asked.push(`${p.get("offset")}/${p.get("limit")}`);
        const offset = Number(p.get("offset"));
        const row = { type: "generic", typeLabel: "Generic", name: `p${offset}`, latest: "1", versionCount: 1, repos: ["g"] };
        return HttpResponse.json({ computedAt: "", ageSeconds: 0, refreshing: false, all: 250, total: 250, offset, limit: 100, types: [], repositories: [], packages: [row] });
      }),
    );
    const user = userEvent.setup();
    renderApp("/packages");
    expect(await rowNames("Packages")).toEqual(["p0"]);
    const pager = screen.getByRole("navigation", { name: "Package list pages" });
    expect(within(pager).getByText("Page 1 of 3")).toBeInTheDocument();
    expect(within(pager).getByRole("button", { name: "Previous" })).toBeDisabled();
    await user.click(within(pager).getByRole("button", { name: "Next" }));
    await waitFor(async () => expect(await rowNames("Packages")).toEqual(["p100"]));
    expect(asked[0]).toBe("0/100");
    expect(asked).toContain("100/100");
  });

  it("honours the project scope", async () => {
    renderApp("/packages?project=beta");
    expect(await rowNames("Packages")).toEqual(["requests"]);
  });

  it("shows the empty state", async () => {
    server.use(
      http.get("*/artifactory/api/v1/packages/index", () =>
        HttpResponse.json({ computedAt: "", ageSeconds: 0, refreshing: false, all: 0, total: 0, offset: 0, limit: 100, types: [], repositories: [], packages: [] }),
      ),
    );
    renderApp("/packages");
    expect(await screen.findByText("No packages yet")).toBeInTheDocument();
  });

  it("shows the project empty state without querying when the project has no repositories", async () => {
    server.use(http.get("*/artifactory/api/repositories", () => HttpResponse.json([])));
    renderApp("/packages?project=alpha");
    expect(await screen.findByText("No packages in this project yet")).toBeInTheDocument();
  });

  it("shows an error with retry", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/v1/packages/index", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "Index failed" }] }, { status: 500 }) : undefined,
      ),
    );
    const user = userEvent.setup();
    renderApp("/packages");
    expect(await screen.findByRole("alert")).toHaveTextContent("Index failed");
    fail = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await rowNames("Packages")).toHaveLength(10);
  });

  it("shows the loading state", async () => {
    renderApp("/packages");
    expect(screen.getByRole("status")).toHaveTextContent("Loading…");
    await rowNames("Packages");
  });

  it("is the Packages entry of the sidebar for non-admins too", async () => {
    state.isAdmin = false;
    renderApp("/packages");
    expect(await rowNames("Packages")).toHaveLength(10);
    expect(screen.queryByRole("button", { name: /delete|remove/i })).not.toBeInTheDocument();
  });
});

describe("package page", () => {
  it("lists versions newest first with the latest marked", async () => {
    renderApp("/packages/generic/pdf-tools");
    expect(await screen.findByRole("heading", { name: "pdf-tools", level: 1 })).toBeInTheDocument();
    const t = await table("Versions");
    const rows = within(t).getAllByRole("row").slice(1);
    expect(rows.map((r) => within(r).getAllByRole("cell")[0].textContent)).toEqual(["1.0.0LatestSkill", "0.9.0Skill"]);
    expect(within(t).getByRole("link", { name: "1.0.0" })).toHaveAttribute("href", "/packages/generic/pdf-tools/1.0.0");
    const summary = screen.getByRole("region", { name: "Summary" });
    expect(within(summary).getByText("skills-local")).toBeInTheDocument();
  });

  it("takes the latest version and integration flags of Maven packages from the GAVC index", async () => {
    server.use(
      http.get("*/artifactory/api/search/versions", ({ request }) => {
        const q = new URL(request.url).searchParams;
        expect([q.get("g"), q.get("a"), q.get("repos")]).toEqual(["org.acme", "demo", "libs-release-local"]);
        return HttpResponse.json({ results: [{ version: "1.2.0", integration: true }] });
      }),
    );
    renderApp("/packages/maven/org.acme%3Ademo");
    const t = await table("Versions");
    await waitFor(() => expect(within(t).getByText("Integration")).toBeInTheDocument());
    expect(within(t).getByText("Latest")).toBeInTheDocument();
  });

  it("says so when the package does not exist", async () => {
    renderApp("/packages/npm/nope");
    expect(await screen.findByRole("alert")).toHaveTextContent("No npm package named nope");
    expect(screen.getByRole("link", { name: "All packages" })).toHaveAttribute("href", "/packages");
  });
});

describe("package version page", () => {
  it("shows the overview with skill metadata, readme and files", async () => {
    renderApp("/packages/generic/pdf-tools/1.0.0");
    expect(await screen.findByRole("heading", { name: "pdf-tools 1.0.0", level: 1 })).toBeInTheDocument();
    const skill = await screen.findByRole("region", { name: "Skill metadata" });
    await waitFor(() => expect(within(skill).getByText("Split, merge and fill PDF forms.")).toBeInTheDocument());
    expect(within(skill).getByText("Read, Bash")).toBeInTheDocument();
    const readme = screen.getByRole("region", { name: "Readme" });
    expect(within(readme).getByText(/Use this skill to split/)).toBeInTheDocument();
    expect(within(readme).queryByText(/allowed-tools/)).not.toBeInTheDocument();
    const files = await table("Files");
    expect(within(files).getByRole("link", { name: "pdf-tools-1.0.0.zip" })).toHaveAttribute(
      "href",
      "/artifacts/skills-local/pdf-tools/1.0.0/pdf-tools-1.0.0.zip",
    );
  });

  it("zooms the readme from the keyboard", async () => {
    const user = userEvent.setup();
    renderApp("/packages/generic/pdf-tools/1.0.0");
    const readme = await screen.findByRole("region", { name: "Readme" });
    await within(readme).findByText(/Use this skill/);
    within(readme).getByRole("button", { name: "Zoom in" }).focus();
    await user.keyboard("{Enter}");
    expect(within(readme).getByText("110%")).toBeInTheDocument();
  });

  it("says there is no readme", async () => {
    renderApp("/packages/npm/lodash/4.17.21");
    expect(await screen.findByText("This version has no readme.")).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Skill metadata" })).not.toBeInTheDocument();
  });

  it("shows a readme error with retry", async () => {
    server.use(http.get("*/artifactory/skills-local/*", () => HttpResponse.json({ errors: [{ status: 500, message: "boom" }] }, { status: 500 })));
    renderApp("/packages/generic/pdf-tools/1.0.0");
    const readme = await screen.findByRole("region", { name: "Readme" });
    expect(await within(readme).findByRole("alert")).toHaveTextContent("boom");
    expect(within(readme).getByRole("button", { name: "Retry" })).toBeInTheDocument();
  });

  it("lists the repositories that hold the version", async () => {
    const user = userEvent.setup();
    renderApp("/packages/pypi/requests/2.32.0?tab=repositories");
    const t = await table("Repositories");
    expect(within(t).getByRole("link", { name: "pypi-local" })).toHaveAttribute("href", "/artifacts/pypi-local/requests/2.32.0/");
    expect(within(t).getByText("requests/2.32.0")).toBeInTheDocument();
    // Tabs are keyboard reachable: arrow to Builds.
    screen.getByRole("tab", { name: "Repositories" }).focus();
    await user.keyboard("{ArrowRight}");
    await waitFor(() => expect(screen.getByRole("tab", { name: "Builds" })).toHaveFocus());
    await waitFor(() => expect(screen.getByRole("tab", { name: "Builds" })).toHaveAttribute("aria-selected", "true"));
  });

  it("lists the build runs that published the version, with the CI server link", async () => {
    renderApp("/packages/maven/org.acme%3Ademo/1.2.0?tab=builds");
    const t = await table("Builds");
    expect(within(t).getByRole("link", { name: "arsenal-backend #42" })).toHaveAttribute("href", "/builds/arsenal-backend/42");
    expect(within(t).getByText("1 of 1")).toBeInTheDocument();
    const ci = within(t).getByRole("link", { name: "Open CI run of arsenal-backend #42" });
    expect(ci).toHaveAttribute("href", "https://ci.example.test/arsenal-backend/runs/42");
    expect(ci).toHaveAttribute("target", "_blank");
    expect(ci).toHaveAttribute("rel", "noopener noreferrer");
  });

  it("says when no build published the version", async () => {
    renderApp("/packages/helm/demo/0.3.0?tab=builds");
    expect(await screen.findByText("No build run published files of this version.")).toBeInTheDocument();
  });

  it("shows a build lookup error with retry", async () => {
    server.use(
      http.post("*/artifactory/api/search/buildArtifacts", () => HttpResponse.json({ errors: [{ status: 500, message: "no builds" }] }, { status: 500 })),
    );
    renderApp("/packages/maven/org.acme%3Ademo/1.2.0?tab=builds");
    expect(await within(await screen.findByRole("region", { name: "Builds" })).findByRole("alert")).toHaveTextContent("no builds");
  });

  it("says so when the version does not exist", async () => {
    renderApp("/packages/generic/pdf-tools/9.9.9");
    expect(await screen.findByRole("alert")).toHaveTextContent("pdf-tools has no version 9.9.9.");
    expect(screen.getByRole("link", { name: "Back to pdf-tools" })).toHaveAttribute("href", "/packages/generic/pdf-tools");
  });

  it("renders in Dutch", async () => {
    renderApp("/packages/generic/pdf-tools/1.0.0", "nl");
    expect(await screen.findByRole("tab", { name: "Overzicht" })).toBeInTheDocument();
    expect(await screen.findByRole("region", { name: "Skill-metadata" })).toBeInTheDocument();
  });
});
