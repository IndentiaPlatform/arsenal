import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { artifactsUrl, parseSplat } from "./paths";
import { createRepoAdapter, folderPath, ListTimeoutError, packageIcon, withTimeout } from "./adapter";
import { dockerRepoFacts } from "./details/dockerRepo";

const browser = () => screen.findByRole("region", { name: "Repository browser" });
/** Re-queries the region: the browser remounts when the URL changes outside it. */
const row = (name: string) =>
  waitFor(() =>
    within(screen.getByRole("region", { name: "Repository browser" })).getByRole("option", { name: new RegExp(name) }),
  );

describe("artifact browser paths", () => {
  it("builds and parses deep links", () => {
    expect(artifactsUrl("libs", "com/a b/", true)).toBe("/artifacts/libs/com/a%20b/");
    expect(artifactsUrl("libs", "/com/a.jar", false, "project=x")).toBe("/artifacts/libs/com/a.jar?project=x");
    expect(artifactsUrl("libs")).toBe("/artifacts/libs/");
    expect(parseSplat("")).toEqual({ folder: "" });
    expect(parseSplat("com/")).toEqual({ folder: "com" });
    expect(parseSplat("com/a.jar")).toEqual({ folder: "com", file: "com/a.jar" });
    expect(parseSplat("a.jar")).toEqual({ folder: "", file: "a.jar" });
    expect(folderPath("")).toBe("/");
    expect(folderPath("/a/b")).toBe("/a/b/");
    expect(packageIcon("Docker")).not.toBe(packageIcon("npm"));
  });

  it("merges cached and upstream content of a remote", async () => {
    const adapter = createRepoAdapter(
      { key: "npm-remote", type: "REMOTE", packageType: "Npm" },
      { uncached: "(not cached)", timeout: "timed out" },
    );
    const { nodes } = await adapter.list("/lodash/");
    expect(nodes.map((n) => [n.name, n.path, n.metadata])).toEqual([
      ["lodash-4.17.21.tgz", "/lodash/lodash-4.17.21.tgz", { cached: true }],
      ["lodash-4.17.20.tgz (not cached)", "/lodash/lodash-4.17.20.tgz", { uncached: true }],
    ]);
    expect(nodes[0].size).toBe(2048);
    const hits = await adapter.search!("*20*", "/lodash/");
    expect(hits.map((n) => n.path)).toEqual(["/lodash/lodash-4.17.20.tgz"]);
  });

  it("shows only cached content when the upstream cannot list", async () => {
    server.use(
      http.get("*/artifactory/api/storage/npm-remote", () => HttpResponse.json({ errors: [{ status: 404 }] }, { status: 404 })),
    );
    const adapter = createRepoAdapter({ key: "npm-remote", type: "REMOTE", packageType: "npm" }, { uncached: "x", timeout: "t" });
    expect((await adapter.list("/")).nodes.map((n) => n.name)).toEqual(["lodash"]);
  });
});

describe("folder listing timeout", () => {
  it("turns a listing that does not answer in time into a timeout error", async () => {
    const hang = (signal: AbortSignal) =>
      new Promise<string>((_, reject) => signal.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError"))));
    const err = await withTimeout(hang, 5, "too slow").catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ListTimeoutError);
    expect((err as Error).message).toBe("too slow");
    await expect(withTimeout(async () => "ok", 1000, "x")).resolves.toBe("ok");
    // Other failures pass through unchanged.
    const boom = new Error("boom");
    await expect(withTimeout(() => Promise.reject(boom), 1000, "x")).rejects.toBe(boom);
  });
});

describe("docker repository facts", () => {
  const BASE = "https://arsenal.example.test";
  const configurations = {
    VIRTUAL: [
      { key: "docker-group", rclass: "virtual" as const, packageType: "docker", repositories: ["docker-hosted", "hub"] },
      { key: "other", rclass: "virtual" as const, packageType: "docker", repositories: ["hub"] },
    ],
  };

  it("names the connector port, counts and groups of a hosted repository", () => {
    const facts = dockerRepoFacts(
      {
        key: "docker-hosted",
        rclass: "local",
        packageType: "docker",
        dockerConnector: { port: 5000, host: "10.0.0.5" },
        dockerStats: { images: 12, tags: 340 },
      },
      BASE,
      configurations,
    );
    expect(facts).toEqual({
      registry: "10.0.0.5:5000",
      pull: "docker pull 10.0.0.5:5000/<image>:<tag>",
      push: "docker push 10.0.0.5:5000/<image>:<tag>",
      insecure: true,
      images: 12,
      tags: 340,
      groups: ["docker-group"],
    });
  });

  it("falls back to the UI host and the repository path", () => {
    const viaUiHost = dockerRepoFacts(
      { key: "d", rclass: "local", packageType: "docker", dockerConnector: { port: 8082 } },
      "https://arsenal.example.test:8443",
    );
    expect(viaUiHost.registry).toBe("arsenal.example.test:8082");
    const pathOnly = dockerRepoFacts({ key: "hub", rclass: "remote", packageType: "docker" }, BASE, configurations);
    expect(pathOnly).toMatchObject({
      registry: "arsenal.example.test",
      pull: "docker pull arsenal.example.test/hub/<image>:<tag>",
      push: undefined,
      insecure: false,
      groups: ["docker-group", "other"],
    });
    expect(pathOnly.images).toBeUndefined();
  });
});

describe("artifacts page", () => {
  it("lists repositories and browses into a folder, keeping the path in the URL", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/artifacts/libs-release-local/");
    expect(await screen.findByRole("heading", { name: "Artifacts" })).toBeInTheDocument();
    const nav = within(await browser()).getByRole("navigation", { name: "Repositories" });
    expect(within(nav).getByRole("button", { name: "libs-release-local" })).toHaveAttribute("aria-current", "page");
    expect(within(nav).getByRole("button", { name: "npm-remote" })).toBeInTheDocument();

    await user.dblClick(await row("com"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/com/"));
    expect(await row("example-1.0.jar")).toBeInTheDocument();
  });

  it("browses a remote's cache storage through the remote", async () => {
    const { router } = renderApp("/artifacts/npm-remote-cache/lodash/");
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/npm-remote/lodash/"));
    expect(screen.queryByText(/does not exist/)).not.toBeInTheDocument();
  });

  it("opens the first repository when the URL names none", async () => {
    const { router } = renderApp("/artifacts?project=beta");
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/pypi-local/"));
    expect(router.state.location.search).toBe("?project=beta");
  });

  it("opens a file with the keyboard and shows its details", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/artifacts/libs-release-local/com/");
    await row("example-1.0.jar");
    (await browser()).focus();
    await user.keyboard("{ArrowDown}{Enter}");
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/com/example-1.0.jar"));
    const details = await screen.findByRole("region", { name: "Details" });
    expect(await within(details).findByText("1 KB")).toBeInTheDocument();
    expect(within(details).getByText("libs-release-local/com/example-1.0.jar")).toBeInTheDocument();
    const native = within(details).getByRole("link", { name: /Open native listing/ });
    expect(native).toHaveAttribute("href", "/artifactory/libs-release-local/com/");
    expect(native).toHaveAttribute("target", "_blank");
  });

  it("deep-links to a file and copies its path", async () => {
    const user = userEvent.setup();
    const writeText = (navigator.clipboard.writeText = async () => {});
    void writeText;
    renderApp("/artifacts/libs-release-local/com/example-1.0.jar");
    expect(await row("example-1.0.jar")).toBeInTheDocument();
    const details = await screen.findByRole("region", { name: "Details" });
    await user.click(within(details).getByRole("button", { name: "Copy path" }));
    expect(await within(details).findByText("Path copied")).toBeInTheDocument();
  });

  it("turns a folder link without a trailing slash into a folder URL", async () => {
    const { router } = renderApp("/artifacts/libs-release-local/com");
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/com/"));
    expect(await row("example-1.0.jar")).toBeInTheDocument();
  });

  it("follows the URL when it changes outside the browser", async () => {
    const { router } = renderApp("/artifacts/libs-release-local/com/");
    await row("example-1.0.jar");
    await router.navigate("/artifacts/libs-federated/");
    expect(await row("release.zip")).toBeInTheDocument();
    const details = await screen.findByRole("region", { name: "Details" });
    expect(within(details).getByText("Federated")).toBeInTheDocument();
  });

  it("marks uncached upstream items of a remote", async () => {
    renderApp("/artifacts/npm-remote/lodash/");
    expect(await row("lodash-4.17.21.tgz")).toBeInTheDocument();
    expect(await row("lodash-4.17.20.tgz \\(not cached\\)")).toBeInTheDocument();
    const details = await screen.findByRole("region", { name: "Details" });
    expect(within(details).getByText("https://registry.npmjs.org")).toBeInTheDocument();
  });

  it("says an uncached remote file is not cached yet", async () => {
    renderApp("/artifacts/npm-remote/lodash/lodash-4.17.20.tgz");
    const details = await screen.findByRole("region", { name: "Details" });
    expect(await within(details).findByText(/Not cached yet/)).toBeInTheDocument();
  });

  it("filters repositories by name and offers to clear a filter that matches nothing", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/artifacts");
    await browser();
    // jsdom gives every element a 0×0 box, so the resize handles claim any
    // pointer event; focus the field and type without clicking.
    const filter = screen.getByRole("textbox", { name: "Filter repositories" });
    filter.focus();
    await user.type(filter, "pypi", { skipClick: true });
    await waitFor(() => expect(router.state.location.search).toBe("?q=pypi"));
    const nav = within(await browser()).getByRole("navigation", { name: "Repositories" });
    await waitFor(() => expect(within(nav).queryByRole("button", { name: "npm-remote" })).not.toBeInTheDocument());
    expect(within(nav).getByRole("button", { name: "pypi-local" })).toBeInTheDocument();
    expect(screen.getByText("1 of 14 repositories")).toBeInTheDocument();

    await user.type(filter, "-nothing", { skipClick: true });
    expect(await screen.findByText("No repositories match")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear filters" }));
    await waitFor(() => expect(router.state.location.search).toBe(""));
    expect(await browser()).toBeInTheDocument();
  });

  it("filters by class from the URL and keeps the browsed repository listed", async () => {
    renderApp("/artifacts/libs-release-local/?class=remote");
    const nav = within(await browser()).getByRole("navigation", { name: "Repositories" });
    expect(within(nav).getByRole("button", { name: "npm-remote" })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: "libs-release-local" })).toBeInTheDocument();
    expect(within(nav).queryByRole("button", { name: "pypi-local" })).not.toBeInTheDocument();
  });

  it("lists only the repositories of the header project", async () => {
    renderApp("/artifacts?project=beta");
    const nav = within(await browser()).getByRole("navigation", { name: "Repositories" });
    await waitFor(() => expect(within(nav).getByRole("button", { name: "pypi-local" })).toBeInTheDocument());
    expect(within(nav).queryByRole("button", { name: "libs-release-local" })).not.toBeInTheDocument();
  });

  it("says when the header project has no repositories", async () => {
    server.use(http.get("*/artifactory/api/repositories", () => HttpResponse.json([])));
    renderApp("/artifacts?project=alpha");
    expect(await screen.findByText("This project has no repositories yet")).toBeInTheDocument();
  });

  it("shows loading, then an error with retry", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/repositories", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "boom" }] }, { status: 500 }) : HttpResponse.json([]),
      ),
    );
    renderApp("/artifacts");
    expect(screen.getByRole("status")).toBeInTheDocument();
    expect(await screen.findByText("boom")).toBeInTheDocument();
    fail = false;
    await userEvent.setup().click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("No repositories yet")).toBeInTheDocument();
  });

  it("shows a folder error inside the browser", async () => {
    server.use(
      http.get("*/artifactory/api/storage/*", () =>
        HttpResponse.json({ errors: [{ status: 500, message: "disk on fire" }] }, { status: 500 }),
      ),
    );
    renderApp("/artifacts/libs-release-local/");
    expect(await within(await browser()).findByText("This folder could not be loaded")).toBeInTheDocument();
    expect(within(await browser()).getByRole("button", { name: "Retry" })).toBeInTheDocument();
  });

  it("says when a repository does not exist", async () => {
    renderApp("/artifacts/nope/");
    expect(await screen.findByRole("alert")).toHaveTextContent("Repository nope does not exist");
  });

  it("redirects old repository links and search hits open the browser", async () => {
    const { router } = renderApp("/repositories/libs-release-local/com/example-1.0.jar");
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/com/example-1.0.jar"));
  });

  it("renders Dutch labels", async () => {
    renderApp("/artifacts/libs-release-local/", "nl");
    expect(await screen.findByRole("heading", { name: "Artefacten" })).toBeInTheDocument();
    expect(await screen.findByRole("region", { name: "Repositorybrowser" })).toBeInTheDocument();
  });
});
