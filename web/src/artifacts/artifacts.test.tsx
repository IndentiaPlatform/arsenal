import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { artifactsUrl, parseSplat } from "./paths";
import { ListTimeoutError, packageIcon, withTimeout } from "./adapter";
import { listFolder } from "./browse/queries";
import { dockerRepoFacts } from "./details/dockerRepo";

const browser = () => screen.findByRole("region", { name: "Repository browser" });
const tree = async () => within(await browser()).getByRole("navigation", { name: "Repositories" });
/** A row of the open folder's table, by the name in its first cell. */
const row = (name: string | RegExp) =>
  waitFor(() => within(screen.getByRole("region", { name: "Repository browser" })).getByRole("button", { name }));

describe("artifact browser paths", () => {
  it("builds and parses deep links", () => {
    expect(artifactsUrl("libs", "com/a b/", true)).toBe("/artifacts/libs/com/a%20b/");
    expect(artifactsUrl("libs", "/com/a.jar", false, "project=x")).toBe("/artifacts/libs/com/a.jar?project=x");
    expect(artifactsUrl("libs")).toBe("/artifacts/libs/");
    expect(parseSplat("")).toEqual({ folder: "" });
    expect(parseSplat("com/")).toEqual({ folder: "com" });
    expect(parseSplat("com/a.jar")).toEqual({ folder: "com", file: "com/a.jar" });
    expect(parseSplat("a.jar")).toEqual({ folder: "", file: "a.jar" });
    expect(packageIcon("Docker")).not.toBe(packageIcon("npm"));
  });

  it("merges cached and upstream content of a remote", async () => {
    const entries = await listFolder("npm-remote", true, "lodash", "timed out");
    expect(entries.map((e) => [e.uri, e.uncached ?? false])).toEqual([
      ["/lodash-4.17.21.tgz", false],
      ["/lodash-4.17.20.tgz", true],
    ]);
    expect(entries[0].size).toBe(2048);
  });

  it("lists a missing folder as empty and passes other errors on", async () => {
    expect(await listFolder("libs-release-local", false, "nope", "t")).toEqual([]);
    server.use(
      http.get("*/artifactory/api/storage/*", () => HttpResponse.json({ errors: [{ status: 500, message: "boom" }] }, { status: 500 })),
    );
    await expect(listFolder("libs-release-local", false, "", "t")).rejects.toThrow("boom");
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
  it("shows the repositories as a tree with their file counts and sizes, largest first", async () => {
    renderApp("/artifacts/libs-release-local/");
    expect(await screen.findByRole("heading", { name: "Artifacts" })).toBeInTheDocument();
    const nav = await tree();
    const current = await within(nav).findByRole("button", { name: /^libs-release-local/ });
    expect(current).toHaveAttribute("aria-current", "page");
    await waitFor(() => expect(current).toHaveTextContent(/12 · 2[.,]5 GB/));
    // Package types are groups; the Maven group is open, the empty repositories are folded away.
    expect(within(nav).getByRole("button", { name: /^maven/i })).toHaveAttribute("aria-expanded", "true");
    const empty = within(nav).getByRole("button", { name: /Empty repositories/ });
    expect(empty).toHaveAttribute("aria-expanded", "false");
    expect(within(nav).queryByRole("button", { name: /^helm-local/ })).not.toBeInTheDocument();
    await userEvent.setup().click(empty);
    expect(within(nav).getByRole("button", { name: /^helm-local/ })).toBeInTheDocument();
    // A remote is never claimed to be empty.
    expect(within(nav).getByRole("button", { name: /^npm-remote/ })).not.toHaveTextContent(/·/);
  });

  it("opens a folder of the tree one level at a time with its own figures", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/artifacts/libs-release-local/");
    const nav = await tree();
    const org = await within(nav).findByRole("button", { name: /^org/ });
    expect(org).toHaveTextContent(/12 · 2[.,]5 GB/);
    await user.click(within(nav).getByRole("button", { name: "Expand org" }));
    expect(await within(nav).findByRole("button", { name: /^acme/ })).toHaveTextContent(/10 · 2 GB/);
    await user.click(within(nav).getByRole("button", { name: /^acme/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/org/acme/"));
  });

  it("shows the folder's figures and a sortable table, and browses into a folder", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/artifacts/libs-release-local/");
    const region = await browser();
    expect(await within(region).findByText("Sub-folders")).toBeInTheDocument();
    const table = await within(region).findByRole("table");
    await waitFor(() => expect(within(table).getAllByRole("row")).toHaveLength(3));
    // The rollup gives org its size: by size first.
    const [, first, second] = within(table).getAllByRole("row");
    expect(first).toHaveTextContent(/org.*12.*2[.,]5 GB/);
    expect(second).toHaveTextContent(/com/);
    await user.click(within(table).getByRole("button", { name: "Name" }));
    expect(within(table).getAllByRole("row")[1]).toHaveTextContent(/com/);
    expect(within(table).getByRole("columnheader", { name: /Name/ })).toHaveAttribute("aria-sort", "ascending");

    await user.click(await row("com"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/com/"));
    expect(await row("example-1.0.jar")).toBeInTheDocument();
  });

  it("opens a file from the table and shows its details", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/artifacts/libs-release-local/com/");
    await user.click(await row("example-1.0.jar"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/com/example-1.0.jar"));
    const details = await screen.findByRole("region", { name: "Details" });
    expect(await within(details).findByText("1 KB")).toBeInTheDocument();
    expect(within(details).getByText("libs-release-local/com/example-1.0.jar")).toBeInTheDocument();
    expect(within(await browser()).getByRole("link", { name: "Download example-1.0.jar" })).toHaveAttribute(
      "href",
      "/artifactory/libs-release-local/com/example-1.0.jar",
    );
    await user.click(screen.getByRole("button", { name: "Close details" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/com/"));
  });

  it("links the folder listing and copies the path from the location bar", async () => {
    const user = userEvent.setup();
    navigator.clipboard.writeText = async () => {};
    renderApp("/artifacts/libs-release-local/com/");
    const location = within(await browser()).getByRole("navigation", { name: "Location" });
    const native = within(await browser()).getByRole("link", { name: /Folder listing/ });
    expect(native).toHaveAttribute("href", "/artifactory/libs-release-local/com/");
    expect(native).toHaveAttribute("target", "_blank");
    await user.click(within(location).getByRole("button", { name: "Copy path" }));
    expect(await within(location).findByText("Path copied")).toBeInTheDocument();
  });

  it("keeps the details pane closed until asked for or a file is selected", async () => {
    const user = userEvent.setup();
    const { router, unmount } = renderApp("/artifacts/libs-release-local/");
    await browser();
    expect(screen.queryByRole("region", { name: "Details" })).not.toBeInTheDocument();
    expect(within(await browser()).getByRole("button", { name: /Set me up/ })).toBeInTheDocument();
    await user.click(within(await browser()).getByRole("button", { name: "Details" }));
    expect(await screen.findByRole("region", { name: "Details" })).toBeInTheDocument();
    expect(router.state.location.search).toBe("?details=1");
    unmount();

    renderApp("/artifacts/libs-release-local/com/");
    await row("example-1.0.jar");
    expect(screen.queryByRole("region", { name: "Details" })).not.toBeInTheDocument();
    await user.click(within(await browser()).getByRole("button", { name: "Details" }));
    expect(await screen.findByRole("region", { name: "Details" })).toBeInTheDocument();
    await user.click(within(await browser()).getByRole("button", { name: "Details", pressed: true }));
    await waitFor(() => expect(screen.queryByRole("region", { name: "Details" })).not.toBeInTheDocument());
  });

  it("filters the open folder and searches the repository or everything", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/artifacts/libs-release-local/com/");
    await row("example-1.0.jar");
    const search = screen.getByRole("searchbox", { name: "Search artifacts" });
    await user.type(search, "*.pom");
    expect(await screen.findByText("Nothing in this folder matches “*.pom”.")).toBeInTheDocument();
    await user.clear(search);
    await user.type(search, "example*");
    expect(await row("example-1.0.jar")).toBeInTheDocument();

    await user.click(screen.getByRole("radio", { name: "Everywhere" }));
    await user.clear(search);
    await user.type(search, "requests");
    // The debounced search can still redraw the hits after a first answer, so wait for the final one.
    await waitFor(() =>
      expect(within(screen.getByRole("region", { name: "Search results" })).getByText("2 found")).toBeInTheDocument(),
    );
    await user.click(await screen.findByRole("button", { name: "requests-2.32.0.tar.gz" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/pypi-local/requests/2.32.0/requests-2.32.0.tar.gz"));
    // The search does not follow into the opened file.
    expect(router.state.location.search).toBe("");
  });

  it("browses a remote's cache storage through the remote", async () => {
    const { router } = renderApp("/artifacts/npm-remote-cache/lodash/");
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/npm-remote/lodash/"));
    expect(screen.queryByText(/does not exist/)).not.toBeInTheDocument();
  });

  it("opens the largest repository when the URL names none", async () => {
    const { router, unmount } = renderApp("/artifacts");
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/"));
    unmount();
    const beta = renderApp("/artifacts?project=beta");
    await waitFor(() => expect(beta.router.state.location.pathname).toBe("/artifacts/pypi-local/"));
    expect(beta.router.state.location.search).toBe("?project=beta");
  });

  it("turns a folder link without a trailing slash into a folder URL", async () => {
    const { router } = renderApp("/artifacts/libs-release-local/com");
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts/libs-release-local/com/"));
    expect(await row("example-1.0.jar")).toBeInTheDocument();
  });

  it("follows the URL when it changes", async () => {
    const { router } = renderApp("/artifacts/libs-release-local/com/");
    await row("example-1.0.jar");
    await router.navigate("/artifacts/libs-federated/?details=1");
    expect(await row("release.zip")).toBeInTheDocument();
    const details = await screen.findByRole("region", { name: "Details" });
    expect(within(details).getByText("Federated")).toBeInTheDocument();
  });

  it("marks uncached upstream items of a remote and says only the cache is listed", async () => {
    renderApp("/artifacts/npm-remote/lodash/");
    expect(await row(/^lodash-4\.17\.21\.tgz/)).toBeInTheDocument();
    expect(await row(/^lodash-4\.17\.20\.tgz.*not cached/)).toBeInTheDocument();
    expect(screen.getByText(/Remote repository of https:\/\/registry\.npmjs\.org: only what has been cached/)).toBeInTheDocument();
  });

  it("explains an empty remote instead of an empty folder", async () => {
    server.use(http.get("*/artifactory/api/storage/npm-remote*", () => HttpResponse.json({ files: [] })));
    renderApp("/artifacts/npm-remote/");
    expect(await screen.findByText("Nothing cached yet")).toBeInTheDocument();
    expect(screen.getByText(/fetches files from https:\/\/registry\.npmjs\.org/)).toBeInTheDocument();
  });

  it("says an uncached remote file is not cached yet", async () => {
    renderApp("/artifacts/npm-remote/lodash/lodash-4.17.20.tgz");
    const details = await screen.findByRole("region", { name: "Details" });
    expect(await within(details).findByText(/Not cached yet/)).toBeInTheDocument();
  });

  it("filters the tree by name and keeps the browsed repository listed", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/artifacts/libs-release-local/");
    await browser();
    await user.type(screen.getByRole("searchbox", { name: "Filter repositories" }), "pypi");
    await waitFor(() => expect(router.state.location.search).toBe("?rf=pypi"));
    const nav = await tree();
    await waitFor(() => expect(within(nav).queryByRole("button", { name: /^npm-remote/ })).not.toBeInTheDocument());
    expect(within(nav).getByRole("button", { name: /^pypi-local/ })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: /^libs-release-local/ })).toBeInTheDocument();
  });

  it("sorts and filters the tree with its own buttons, kept in the URL", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/artifacts/libs-release-local/");
    const nav = await tree();
    await within(nav).findByRole("button", { name: /^libs-release-local/ });
    const sorts = screen.getByRole("group", { name: "Sort" });
    const size = within(sorts).getByRole("button", { name: /Size/ });
    await waitFor(() => expect(size).toHaveAttribute("aria-pressed", "true"));

    // Name sorts A to Z; pressing it again turns the order around.
    await user.click(within(sorts).getByRole("button", { name: "Name" }));
    await waitFor(() => expect(router.state.location.search).toBe("?ts=name-asc"));
    const groupHeads = () => within(nav).getAllByRole("button", { expanded: true }).filter((b) => b.id.startsWith("ar-tree-group-"));
    const ascending = groupHeads().map((b) => b.id);
    expect(ascending).toEqual([...ascending].sort());
    await user.click(within(sorts).getByRole("button", { name: /Sorted by Name, ascending/ }));
    await waitFor(() => expect(router.state.location.search).toBe("?ts=name-desc"));
    expect(groupHeads().map((b) => b.id)).toEqual([...ascending].reverse());

    // Only the remotes, in one list.
    await user.click(screen.getByRole("button", { name: /^Remote\s*\d/ }));
    await user.click(screen.getByRole("button", { name: "By type" }));
    await waitFor(() => expect(router.state.location.search).toBe("?ts=name-desc&tc=remote&tg=flat"));
    expect(within(nav).getByRole("button", { name: /All repositories/ })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: /^npm-remote/ })).toBeInTheDocument();
    expect(within(nav).queryByRole("button", { name: /^pypi-local/ })).not.toBeInTheDocument();
    // The browsed repository stays listed.
    expect(within(nav).getByRole("button", { name: /^libs-release-local/ })).toBeInTheDocument();
  });

  it("hides the empty repositories on request", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/artifacts/libs-release-local/");
    const nav = await tree();
    await within(nav).findByRole("button", { name: /Empty repositories/ });
    await user.click(screen.getByRole("button", { name: "Hide empty" }));
    await waitFor(() => expect(router.state.location.search).toBe("?te=hide"));
    expect(within(nav).queryByRole("button", { name: /Empty repositories/ })).not.toBeInTheDocument();
  });

  it("lists only the repositories of the header project", async () => {
    renderApp("/artifacts?project=beta");
    const nav = await tree();
    await waitFor(() => expect(within(nav).getByRole("button", { name: /^pypi-local/ })).toBeInTheDocument());
    expect(within(nav).queryByRole("button", { name: /^libs-release-local/ })).not.toBeInTheDocument();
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
    expect(screen.getAllByRole("status").length).toBeGreaterThan(0);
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
    expect(await within(await browser()).findByText("disk on fire")).toBeInTheDocument();
    expect(within(await browser()).getAllByRole("button", { name: "Retry" }).length).toBeGreaterThan(0);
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
    expect(await screen.findByText("Submappen")).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: "Overal" })).toBeInTheDocument();
  });
});
