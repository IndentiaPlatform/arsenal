import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { server } from "../mocks/server";
import { state } from "../mocks/handlers";
import { renderApp } from "../test/render";
import { infoRows, pageCount, parseArtifactQuery, parsePage, patternRows, runArtifactSearch, searchScope, sortRows } from "./artifactSearch";

const results = () => screen.findByRole("region", { name: "Search results" }, { timeout: 3000 });

/** `count` files `lib-<n>.jar` in libs-release-local, answered with details. */
function manyFiles(count: number) {
  server.use(
    http.get("*/artifactory/api/search/artifact", () =>
      HttpResponse.json({
        results: Array.from({ length: count }, (_, i) => {
          const n = String(i + 1).padStart(2, "0");
          return { uri: `/artifactory/api/storage/libs-release-local/lib/lib-${n}.jar`, repo: "libs-release-local", path: `/lib/lib-${n}.jar`, size: "2048" };
        }),
      }),
    ),
  );
}

describe("artifact search model", () => {
  it("tells names from repo:path patterns", () => {
    expect(parseArtifactQuery("example")).toEqual({ kind: "name", name: "*example*" });
    expect(parseArtifactQuery(" *.jar ")).toEqual({ kind: "name", name: "*.jar" });
    expect(parseArtifactQuery("libs:/com/**/*.jar")).toEqual({ kind: "pattern", repo: "libs", path: "com/**/*.jar" });
    expect(parseArtifactQuery("a b:c").kind).toBe("name");
  });

  it("scopes to the picked repository or the project's repositories", () => {
    expect(searchScope(undefined, undefined)).toBeUndefined();
    expect(searchScope("a", undefined)).toEqual(["a"]);
    expect(searchScope(undefined, ["a", "b"])).toEqual(["a", "b"]);
    expect(searchScope("a", ["a", "b"])).toEqual(["a"]);
    expect(searchScope("c", ["a", "b"])).toEqual([]);
  });

  it("builds rows from detailed hits, URIs and pattern files", () => {
    expect(infoRows([{ uri: "/artifactory/api/storage/r/a/b.jar", size: "10", lastModified: "2026-01-01T00:00:00Z" }, { uri: "nope" }])).toEqual([
      { id: "r/a/b.jar", repo: "r", path: "a/b.jar", name: "b.jar", folder: "a", size: 10, modified: "2026-01-01T00:00:00Z" },
    ]);
    expect(infoRows([{ uri: "x", repo: "r", path: "/top.txt", size: "" }])[0]).toMatchObject({ name: "top.txt", folder: "", size: undefined });
    expect(patternRows("r", ["a/x.jar", "a/"])).toEqual([{ id: "r/a/x.jar", repo: "r", path: "a/x.jar", name: "x.jar", folder: "a", size: undefined, modified: undefined }]);
    expect(sortRows(patternRows("r", ["b", "a"])).map((r) => r.path)).toEqual(["a", "b"]);
  });

  it("pages 25 rows and clamps the page", () => {
    expect(pageCount(0)).toBe(1);
    expect(pageCount(26)).toBe(2);
    expect(parsePage("9", 2)).toBe(2);
    expect(parsePage("x", 2)).toBe(1);
    expect(parsePage("0", 2)).toBe(1);
  });

  it("asks for a repository for a *: pattern and refuses repositories outside the scope", async () => {
    expect(await runArtifactSearch("*:com/*", undefined)).toEqual({ status: "needsRepository" });
    expect(await runArtifactSearch("pypi-local:**/*", ["libs-release-local"])).toEqual({ status: "outOfScope" });
    expect(await runArtifactSearch("example", [])).toEqual({ status: "outOfScope" });
    const one = await runArtifactSearch("*:com/*.jar", ["libs-release-local"]);
    expect(one).toEqual({ status: "ok", rows: [expect.objectContaining({ repo: "libs-release-local", path: "com/example-1.0.jar" })] });
  });
});

describe("artifact results page", () => {
  it("lists name, path, repository, size and modified with open and download actions", async () => {
    renderApp("/search?type=artifacts&q=*.jar");
    const region = await results();
    const row = within(region).getByRole("link", { name: "example-1.0.jar" }).closest("tr")!;
    const cells = within(row).getAllByRole("cell").map((c) => c.textContent);
    expect(cells.slice(1, 3)).toEqual(["com", "libs-release-local"]);
    expect(cells[3]).toMatch(/KB/);
    expect(cells[4]).not.toBe("—");
    expect(within(row).getByRole("link", { name: "Open example-1.0.jar in the tree" })).toHaveAttribute("href", "/artifacts/libs-release-local/com/example-1.0.jar");
    const download = within(row).getByRole("link", { name: "Download example-1.0.jar" });
    expect(download).toHaveAttribute("href", "/artifactory/libs-release-local/com/example-1.0.jar");
    expect(download).toHaveAttribute("download", "example-1.0.jar");
    expect(within(region).getByText("1 results")).toBeInTheDocument();
  });

  it("asks the server for result details", async () => {
    let detail: string | null = null;
    server.use(
      http.get("*/artifactory/api/search/artifact", ({ request }) => {
        detail = request.headers.get("X-Result-Detail");
        return HttpResponse.json({ results: [] });
      }),
    );
    renderApp("/search?type=artifacts&q=zzz");
    expect(await screen.findByText("No results")).toBeInTheDocument();
    expect(detail).toBe("info");
  });

  it("narrows to one repository with the filter and clears it", async () => {
    let repos: string | null = "unset";
    server.use(
      http.get("*/artifactory/api/search/artifact", ({ request }) => {
        repos = new URL(request.url).searchParams.get("repos");
        return HttpResponse.json({ results: [] });
      }),
    );
    const user = userEvent.setup();
    const { router } = renderApp("/search?type=artifacts&q=requests&page=2");
    expect(await screen.findByText("No results")).toBeInTheDocument();
    expect(repos).toBeNull();
    await user.click(screen.getByRole("combobox", { name: "Repository" }));
    await user.click(await screen.findByRole("option", { name: "pypi-local" }));
    await waitFor(() => expect(router.state.location.search).toBe("?type=artifacts&q=requests&repo=pypi-local"));
    expect(await screen.findByText("Nothing matches “requests” in pypi-local.")).toBeInTheDocument();
    expect(repos).toBe("pypi-local");
    await user.click(screen.getByRole("button", { name: "Search all repositories" }));
    await waitFor(() => expect(router.state.location.search).toBe("?type=artifacts&q=requests"));
  });

  it("searches only the repositories of the header project", async () => {
    let repos: string | null = null;
    server.use(
      http.get("*/artifactory/api/search/artifact", ({ request }) => {
        repos = new URL(request.url).searchParams.get("repos");
        return HttpResponse.json({ results: [] });
      }),
    );
    renderApp("/search?type=artifacts&q=x&project=beta");
    expect(await screen.findByText("No results")).toBeInTheDocument();
    expect(repos).toBe("pypi-local");
  });

  it("says when the project has no repositories or the picked one is outside it", async () => {
    state.repos = state.repos.filter((r) => r.projectKey !== "beta");
    const { unmount } = renderApp("/search?type=artifacts&q=x&project=beta");
    expect(await screen.findByText("The project “beta” has no repositories yet.")).toBeInTheDocument();
    unmount();
    renderApp("/search?type=artifacts&q=x&project=alpha&repo=pypi-local");
    expect(await screen.findByText("pypi-local is not part of the project “alpha”.")).toBeInTheDocument();
  });

  it("runs a repo:path pattern search", async () => {
    renderApp(`/search?type=artifacts&q=${encodeURIComponent("pypi-local:requests/**/*.whl")}`);
    const region = await results();
    expect(within(region).getByRole("link", { name: "requests-2.32.0-py3-none-any.whl" })).toHaveAttribute(
      "href",
      "/artifacts/pypi-local/requests/2.32.0/requests-2.32.0-py3-none-any.whl",
    );
    expect(within(region).getByText(/path pattern/)).toBeInTheDocument();
  });

  it("asks for a repository for a pattern over every repository", async () => {
    renderApp(`/search?type=artifacts&q=${encodeURIComponent("*:com/*")}`);
    expect(await screen.findByRole("alert")).toHaveTextContent("A path pattern searches one repository");
  });

  it("pages the results in the URL", async () => {
    manyFiles(30);
    const user = userEvent.setup();
    const { router } = renderApp("/search?type=artifacts&q=lib");
    const region = await results();
    expect(within(region).getByText("1–25 of 30 results")).toBeInTheDocument();
    expect(within(region).getByRole("link", { name: "lib-25.jar" })).toBeInTheDocument();
    const pages = within(region).getByRole("navigation", { name: "Result pages" });
    await user.click(within(pages).getByRole("link", { name: "Next" }));
    expect(router.state.location.search).toBe("?type=artifacts&q=lib&page=2");
    expect(await within(region).findByText("26–30 of 30 results")).toBeInTheDocument();
    expect(within(region).getByRole("link", { name: "lib-30.jar" })).toBeInTheDocument();
    expect(within(region).queryByRole("link", { name: "lib-01.jar" })).not.toBeInTheDocument();
    await user.click(within(pages).getByRole("link", { name: "Page 1" }));
    expect(router.state.location.search).toBe("?type=artifacts&q=lib");
  });

  it("starts a new query on page 1", async () => {
    manyFiles(30);
    const user = userEvent.setup();
    const { router } = renderApp("/search?type=artifacts&q=lib&page=2");
    await results();
    const input = within(screen.getByRole("search", { name: "Search" })).getByLabelText("Search for");
    await user.clear(input);
    await user.type(input, "lib-0{Enter}");
    expect(router.state.location.search).toBe("?type=artifacts&q=lib-0");
  });

  it("shows the search error and retries", async () => {
    let calls = 0;
    server.use(
      http.get("*/artifactory/api/search/artifact", () => {
        calls += 1;
        return calls === 1 ? HttpResponse.json({ errors: [{ status: 500, message: "Search index offline" }] }, { status: 500 }) : HttpResponse.json({ results: [] });
      }),
    );
    const user = userEvent.setup();
    renderApp("/search?type=artifacts&q=x");
    expect(await screen.findByRole("alert")).toHaveTextContent("Search index offline");
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("No results")).toBeInTheDocument();
  });

  it("shows when the project's repositories cannot be read", async () => {
    server.use(http.get("*/artifactory/api/repositories", () => HttpResponse.json({ errors: [{ status: 500, message: "Repositories offline" }] }, { status: 500 })));
    renderApp("/search?type=artifacts&q=x&project=alpha");
    expect(await screen.findByRole("alert")).toHaveTextContent("Repositories offline");
  });

  it("works for non-admins", async () => {
    state.isAdmin = false;
    renderApp("/search?type=artifacts&q=example");
    expect(await within(await results()).findByRole("link", { name: "example-1.0.jar" })).toBeInTheDocument();
  });

  it("renders Dutch strings", async () => {
    renderApp("/search?type=artifacts&q=example", "nl");
    const region = await screen.findByRole("region", { name: "Zoekresultaten" }, { timeout: 3000 });
    expect(within(region).getByRole("columnheader", { name: "Grootte" })).toBeInTheDocument();
    expect(within(region).getByRole("link", { name: "example-1.0.jar downloaden" })).toBeInTheDocument();
  });
});
