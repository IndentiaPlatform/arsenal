import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { server } from "../mocks/server";
import { state } from "../mocks/handlers";
import { renderApp } from "../test/render";
import {
  artifactHits,
  packageHits,
  parseSearchScope,
  searchHref,
  storageUriToItem,
  wildcardMatcher,
  wildcardRegExp,
} from "./model";
import { pushRecent, readRecent, RECENT_KEY, RECENT_MAX } from "./recent";

const header = async () => (await screen.findAllByRole("banner", {}, { timeout: 3000 }))[0];

describe("search model", () => {
  it("matches wildcards case-insensitively and escapes regex characters", () => {
    expect(wildcardMatcher("EXA*le")("my-example.jar")).toBe(true);
    expect(wildcardMatcher("a?c")("xabcx")).toBe(true);
    expect(wildcardMatcher("a.c")("abc")).toBe(false);
    expect(wildcardRegExp("*.jar", true).test("x.jar")).toBe(true);
    expect(wildcardRegExp("*.jar", true).test("x.jar.sha1")).toBe(false);
  });

  it("maps storage URIs to tree routes", () => {
    expect(storageUriToItem("http://h/artifactory/api/storage/libs/com/a%20b.jar")).toEqual({
      repo: "libs",
      path: "com/a b.jar",
    });
    expect(storageUriToItem("http://h/other")).toBeNull();
    expect(artifactHits(["/artifactory/api/storage/libs/com/a.jar", "nope"])).toEqual([
      {
        id: "artifacts:libs/com/a.jar",
        type: "artifacts",
        label: "a.jar",
        detail: "libs/com/a.jar",
        to: "/artifacts/libs/com/a.jar",
      },
    ]);
  });

  it("collapses the files of one package into one hit", () => {
    const hits = packageHits("requ", ["requests/2.0/requests-2.0.whl", "requests/2.0/requests-2.0.tar.gz", "other/x"]);
    expect(hits).toEqual([
      { id: "packages:requests", type: "packages", label: "requests", detail: "2", to: "/packages?q=requests" },
    ]);
  });

  it("parses types and builds result URLs with the project scope", () => {
    expect(parseSearchScope("builds")).toBe("builds");
    expect(parseSearchScope("bogus")).toBe("all");
    expect(parseSearchScope(null)).toBe("all");
    expect(searchHref("builds", " x ", "alpha")).toBe("/search?type=builds&q=x&project=alpha");
    // Everything is the default, so its address has no type.
    expect(searchHref("all", " x ", "alpha")).toBe("/search?q=x&project=alpha");
  });

  it("keeps a bounded, de-duplicated recent list and ignores junk", () => {
    for (let i = 0; i < RECENT_MAX + 2; i++) pushRecent({ kind: "query", type: "builds", label: `q${i}`, to: `/search?q=${i}` });
    pushRecent({ kind: "query", type: "builds", label: "q3", to: "/search?q=3" });
    const list = readRecent();
    expect(list).toHaveLength(RECENT_MAX);
    expect(list[0].label).toBe("q3");
    expect(list.filter((e) => e.to === "/search?q=3")).toHaveLength(1);
    localStorage.setItem(RECENT_KEY, JSON.stringify([{ kind: "item", type: "x", label: "a", to: "/a" }, { to: "//evil" }]));
    expect(readRecent()).toEqual([]);
    localStorage.setItem(RECENT_KEY, "{not json");
    expect(readRecent()).toEqual([]);
  });
});

describe("header search", () => {
  it("searches everything by default, opens the result page on Enter and lists artifacts linked to the tree", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/");
    expect(within(await header()).getByRole("combobox", { name: "Search in" })).toHaveValue("all");
    const box = await within(await header()).findByRole("textbox", { name: "Search everything…" });
    await user.type(box, "example{Enter}");
    expect(router.state.location.pathname).toBe("/search");
    expect(router.state.location.search).toBe("?q=example");
    const results = await screen.findByRole("region", { name: "Search results" });
    const link = within(results).getByRole("link", { name: "example-1.0.jar" });
    expect(link).toHaveAttribute("href", "/artifacts/libs-release-local/com/example-1.0.jar");
    expect(within(results).getByRole("link", { name: "example-1.0.pom" })).toBeInTheDocument();
    expect(screen.getByText("2 results")).toBeInTheDocument();
  });

  it("searches the picked type within the header project scope", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/?project=alpha");
    await user.selectOptions(await within(await header()).findByRole("combobox", { name: "Search in" }), "builds");
    await user.type(within(await header()).getByRole("textbox", { name: "Search Builds…" }), "arsenal");
    await user.click(within(await header()).getByRole("button", { name: "Search" }));
    expect(router.state.location.search).toBe("?type=builds&q=arsenal&project=alpha");
    const table = await screen.findByRole("table", { name: "Search results" });
    expect(within(table).getByRole("link", { name: "arsenal-backend" })).toHaveAttribute(
      "href",
      "/builds/arsenal-backend?project=alpha",
    );
    expect(within(table).queryByText("arsenal-web")).not.toBeInTheDocument();
  });

  it("does not search for an empty query", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/");
    await user.type(await within(await header()).findByRole("textbox", { name: "Search everything…" }), "   {Enter}");
    expect(router.state.location.pathname).toBe("/");
  });

  it("is offered to non-admins too", async () => {
    state.isAdmin = false;
    renderApp("/");
    expect(await within(await header()).findByRole("search")).toBeInTheDocument();
  });
});

describe("search page", () => {
  it("groups the results of every type, with a count per type", async () => {
    const { router } = renderApp("/search?q=arsenal");
    const form = await screen.findByRole("search", { name: "Search" });
    expect(within(form).getByLabelText("Search in")).toHaveValue("all");
    const builds = await screen.findByRole("region", { name: "Builds" });
    expect(within(builds).getByRole("link", { name: "arsenal-web" })).toHaveAttribute("href", "/builds/arsenal-web");
    const bundles = await screen.findByRole("region", { name: "Release bundles" });
    expect(within(bundles).getByRole("link", { name: "arsenal-release" })).toBeInTheDocument();
    const counts = screen.getByRole("navigation", { name: "Results per type" });
    const buildCount = await within(counts).findByRole("link", { name: /^Builds: \d+$/ });
    expect(buildCount).toHaveAttribute("href", "/search?type=builds&q=arsenal");
    expect(router.state.location.search).toBe("?q=arsenal");
  });

  it("caps each type and links to the rest", async () => {
    server.use(
      http.get("*/artifactory/api/build", () =>
        HttpResponse.json({
          builds: Array.from({ length: 7 }, (_, i) => ({ uri: `/nightly-${i}`, lastStarted: "2026-01-01T00:00:00Z" })),
        }),
      ),
    );
    renderApp("/search?q=nightly");
    const builds = await screen.findByRole("region", { name: "Builds" });
    expect(within(builds).getAllByRole("link", { name: /^nightly-/ })).toHaveLength(5);
    expect(within(builds).getByRole("link", { name: "Show all 7 in Builds" })).toHaveAttribute(
      "href",
      "/search?type=builds&q=nightly",
    );
    expect(await screen.findByText(/^Nothing found in .*Release bundles\.$/)).toBeInTheDocument();
  });

  it("marks a type whose search failed instead of waiting for its count", async () => {
    server.use(
      http.get("*/lifecycle/api/v2/release_bundle/names", () =>
        HttpResponse.json({ errors: [{ status: 400, message: "Bundles unavailable" }] }, { status: 400 }),
      ),
    );
    renderApp("/search?q=arsenal");
    const alert = await screen.findByRole("alert", {}, { timeout: 10000 });
    expect(alert).toHaveTextContent("Release bundles could not be searched: Bundles unavailable");
    expect(within(alert).getByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Release bundles" })).not.toBeInTheDocument();
    const counts = screen.getByRole("navigation", { name: "Results per type" });
    expect(within(counts).getByRole("link", { name: "Release bundles: —" })).toBeInTheDocument();
  });

  it("says so once when no type has a hit", async () => {
    renderApp("/search?q=zzzz-nothing");
    expect(
      await screen.findByText("Nothing matches “zzzz-nothing” in artifacts, packages, builds or release bundles."),
    ).toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "Results per type" })).not.toBeInTheDocument();
  });

  it("prompts for a query when none is given", async () => {
    renderApp("/search");
    expect(await screen.findByText("What are you looking for?")).toBeInTheDocument();
  });

  it("shows the empty state when nothing matches", async () => {
    renderApp("/search?type=releaseBundles&q=zzz");
    expect(await screen.findByText("No results")).toBeInTheDocument();
    expect(screen.getByText("Nothing matches “zzz” in Release bundles.")).toBeInTheDocument();
  });

  it("lists release bundles (v2) and packages", async () => {
    const { unmount } = renderApp("/search?type=releaseBundles&q=arsenal");
    const table = await screen.findByRole("table", { name: "Search results" });
    expect(within(table).getByRole("link", { name: "arsenal-release" })).toHaveAttribute(
      "href",
      "/release-bundles/arsenal-release",
    );
    expect(within(table).getByText("1.2.0")).toBeInTheDocument();
    unmount();
    renderApp("/search?type=packages&q=requests");
    const pkgs = await screen.findByRole("table", { name: "Search results" });
    expect(within(pkgs).getByRole("link", { name: "requests" })).toHaveAttribute("href", "/packages?q=requests");
  });

  it("shows the error and retries", async () => {
    let calls = 0;
    server.use(
      http.get("*/artifactory/api/build", () => {
        calls += 1;
        return calls === 1
          ? HttpResponse.json({ errors: [{ status: 500, message: "Build index offline" }] }, { status: 500 })
          : HttpResponse.json({ builds: [{ uri: "/nightly" }] });
      }),
    );
    const user = userEvent.setup();
    renderApp("/search?type=builds&q=night");
    expect(await screen.findByRole("alert")).toHaveTextContent("Build index offline");
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("link", { name: "nightly" })).toBeInTheDocument();
  });

  it("re-runs from the page form with labelled controls", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/search?type=artifacts&q=example");
    const form = await screen.findByRole("search", { name: "Search" });
    await user.selectOptions(within(form).getByLabelText("Search in"), "builds");
    const input = within(form).getByLabelText("Search for");
    await user.clear(input);
    await user.type(input, "nightly{Enter}");
    expect(router.state.location.search).toBe("?type=builds&q=nightly");
    expect(await screen.findByRole("link", { name: "nightly" })).toBeInTheDocument();
    // The header follows the result page.
    expect(within(await header()).getByRole("textbox", { name: "Search Builds…" })).toHaveValue("nightly");
  });

  it("renders Dutch strings", async () => {
    renderApp("/search", "nl");
    expect(await screen.findByText("Waar zoekt u naar?")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Zoeken" })).toBeInTheDocument();
  });
});

describe("command palette", () => {
  it("opens with Ctrl+K, shows live results and remembers the opened item", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/");
    await within(await header()).findByRole("search");
    await user.keyboard("{Control>}k{/Control}");
    const dialog = await screen.findByRole("dialog", { name: "Search Arsenal" });
    expect(within(dialog).getByText("No recent searches yet.")).toBeInTheDocument();

    await user.type(within(dialog).getByRole("combobox", { name: "Search everything…" }), "arsenal");
    expect(within(dialog).getByText("Search everything for “arsenal”")).toBeInTheDocument();
    const option = await within(dialog).findByRole("option", { name: /arsenal-web/ });
    expect(await within(dialog).findByRole("option", { name: /arsenal-release/ })).toBeInTheDocument();
    await user.click(option);
    expect(router.state.location.pathname).toBe("/builds/arsenal-web");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    await user.keyboard("{Meta>}k{/Meta}");
    const again = await screen.findByRole("dialog");
    expect(within(again).getByRole("option", { name: /arsenal-web/ })).toBeInTheDocument();
    await user.click(within(again).getByRole("option", { name: "Clear recent" }));
    expect(within(again).getByText("No recent searches yet.")).toBeInTheDocument();
  });

  it("runs the full search with Enter and reports a failing type", async () => {
    server.use(
      http.get("*/lifecycle/api/v2/release_bundle/names", () =>
        HttpResponse.json({ errors: [{ status: 503, message: "Lifecycle unavailable" }] }, { status: 503 }),
      ),
    );
    const user = userEvent.setup();
    const { router } = renderApp("/");
    await within(await header()).findByRole("search");
    await user.keyboard("{Control>}k{/Control}");
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByRole("combobox"), "ex");
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Release bundles could not be searched: Lifecycle unavailable",
    );
    await user.keyboard("{Enter}");
    expect(router.state.location.search).toBe("?q=ex");
  });

  it("asks for two characters before searching", async () => {
    const user = userEvent.setup();
    renderApp("/");
    await within(await header()).findByRole("search");
    await user.keyboard("{Control>}k{/Control}");
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByRole("combobox"), "e");
    expect(within(dialog).getByText("Type at least two characters.")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
});
