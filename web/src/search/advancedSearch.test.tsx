import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { server } from "../mocks/server";
import { state } from "../mocks/handlers";
import { renderApp } from "../test/render";
import {
  advancedChips,
  advancedParams,
  buildFromUri,
  dayEnd,
  dayStart,
  parseAdvanced,
  runAdvancedSearch,
  validateAdvanced,
  type AdvancedQuery,
} from "./advancedSearch";

const DEMO_SHA1 = "8843d7f92416211de9ebb963ff4ce28125932878";
const results = () => screen.findByRole("region", { name: "Search results" }, { timeout: 3000 });
const roundTrip = (q: AdvancedQuery) => parseAdvanced(advancedParams(q, new URLSearchParams()));
const url = (q: AdvancedQuery, extra = "") => `/search?${advancedParams(q, new URLSearchParams()).toString()}${extra}`;

describe("advanced search model", () => {
  it("keeps every kind of criteria in the URL", () => {
    const all: AdvancedQuery[] = [
      { kind: "prop", props: [["build.name", "a=b"], ["qa", "ok"]] },
      { kind: "checksum", algo: "md5", sum: "d41d8cd98f00b204e9800998ecf8427e" },
      { kind: "badChecksum", algo: "md5" },
      { kind: "gavc", g: "org.acme", a: "demo", v: undefined, c: "sources" },
      { kind: "dates", field: "downloaded", from: "2026-01-01", to: undefined },
      { kind: "archive", entry: "*Main.class" },
      { kind: "usage", since: "2026-06-01" },
    ];
    for (const q of all) expect(roundTrip(q)).toEqual(q);
    const p = advancedParams({ kind: "archive", entry: "x" }, new URLSearchParams("q=old&page=3&repo=r&project=alpha&sum=1"));
    expect(p.toString()).toBe("repo=r&project=alpha&type=artifacts&adv=archive&entry=x");
    expect(advancedParams(undefined, p).toString()).toBe("repo=r&project=alpha&type=artifacts");
    expect(parseAdvanced(new URLSearchParams("q=x"))).toBeUndefined();
  });

  it("checks the criteria", () => {
    expect(validateAdvanced({ kind: "prop", props: [] })).toBe("search.adv.error.propNone");
    expect(validateAdvanced({ kind: "prop", props: [["k", ""]] })).toBe("search.adv.error.propEmpty");
    expect(validateAdvanced({ kind: "prop", props: [["k", "1"], ["k", "2"]] })).toBe("search.adv.error.propDuplicate");
    expect(validateAdvanced({ kind: "checksum", algo: "sha1", sum: "abc" })).toBe("search.adv.error.checksum.sha1");
    expect(validateAdvanced({ kind: "checksum", algo: "sha1", sum: DEMO_SHA1 })).toBeUndefined();
    expect(validateAdvanced({ kind: "gavc", v: "1.0" })).toBe("search.adv.error.gavc");
    expect(validateAdvanced({ kind: "dates", field: "created" })).toBe("search.adv.error.datesNone");
    expect(validateAdvanced({ kind: "dates", field: "created", from: "2026-13-45" })).toBe("search.adv.error.date");
    expect(validateAdvanced({ kind: "dates", field: "created", from: "2026-02-01", to: "2026-01-01" })).toBe("search.adv.error.dateOrder");
    expect(validateAdvanced({ kind: "archive", entry: "" })).toBe("search.adv.error.archive");
    expect(validateAdvanced({ kind: "usage", since: "" })).toBe("search.adv.error.date");
  });

  it("shows criteria as chips that each remove one criterion", () => {
    const gavc = advancedChips({ kind: "gavc", g: "org.acme", a: "demo" });
    expect(gavc.map((c) => c.id)).toEqual(["g", "a"]);
    expect(gavc[0].without).toEqual({ kind: "gavc", g: undefined, a: "demo" });
    const one = advancedChips({ kind: "gavc", a: "demo" });
    expect(one[0].without).toBeUndefined();
    const props = advancedChips({ kind: "prop", props: [["a", "1"], ["b", "2"]] });
    expect(props[1].without).toEqual({ kind: "prop", props: [["a", "1"]] });
    expect(advancedChips({ kind: "checksum", algo: "sha256", sum: "a".repeat(64) })[0].values.sum).toBe("aaaaaaaaaaaa…");
  });

  it("reads build URIs and day bounds", () => {
    expect(buildFromUri("http://x/artifactory/api/build/my%20app/42")).toEqual({ name: "my app", number: "42" });
    expect(buildFromUri("nope")).toBeUndefined();
    expect(dayEnd("2026-01-01") - dayStart("2026-01-01")).toBe(86_399_999);
  });

  it("searches nothing when no repository is in scope", async () => {
    expect(await runAdvancedSearch({ kind: "archive", entry: "x" }, [])).toEqual({ status: "outOfScope" });
  });

  it("treats a 404 as no results", async () => {
    server.use(http.get("*/artifactory/api/search/usage", () => HttpResponse.json({ errors: [{ status: 404, message: "No results found." }] }, { status: 404 })));
    expect(await runAdvancedSearch({ kind: "usage", since: "2026-01-01" }, undefined)).toEqual({ status: "ok", rows: [] });
  });
});

describe("advanced search panel", () => {
  it("searches by property, keeps it in the URL and removes it with its chip", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/search?type=artifacts");
    await user.click(await screen.findByRole("button", { name: "Advanced search" }));
    const form = screen.getByRole("form", { name: "Property" });
    await user.type(within(form).getByRole("textbox", { name: "Key of property 1" }), "build.name");
    await user.type(within(form).getByRole("textbox", { name: "Value of property 1" }), "arsenal-backend");
    await user.click(within(form).getByRole("button", { name: "Add property" }));
    await user.type(within(form).getByRole("textbox", { name: "Key of property 2" }), "qa.status");
    await user.type(within(form).getByRole("textbox", { name: "Value of property 2" }), "smoke");
    await user.click(within(form).getByRole("button", { name: "Search" }));
    expect(router.state.location.search).toBe("?type=artifacts&adv=prop&p=build.name%3Darsenal-backend&p=qa.status%3Dsmoke");
    const region = await results();
    expect(within(region).getByRole("link", { name: "demo-1.2.0.jar" })).toBeInTheDocument();
    expect(within(region).getByText("1 results")).toBeInTheDocument();

    const criteria = screen.getByRole("list", { name: "Criteria:" });
    expect(within(criteria).getByText("build.name = arsenal-backend")).toBeInTheDocument();
    await user.click(within(criteria).getByRole("button", { name: "Remove criterion qa.status = smoke" }));
    expect(router.state.location.search).toBe("?type=artifacts&adv=prop&p=build.name%3Darsenal-backend");
    await user.click(screen.getByRole("button", { name: "Clear criteria" }));
    expect(router.state.location.search).toBe("?type=artifacts");
    expect(await screen.findByText("What are you looking for?")).toBeInTheDocument();
  });

  it("refuses incomplete properties without searching", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/search?type=artifacts");
    await user.click(await screen.findByRole("button", { name: "Advanced search" }));
    const form = screen.getByRole("form", { name: "Property" });
    await user.type(within(form).getByRole("textbox", { name: "Key of property 1" }), "build.name");
    await user.click(within(form).getByRole("button", { name: "Search" }));
    expect(within(form).getByRole("alert")).toHaveTextContent("Every property needs a key and a value.");
    expect(within(form).getByRole("textbox", { name: "Key of property 1" })).toHaveAttribute("aria-invalid", "true");
    expect(router.state.location.search).toBe("?type=artifacts");
  });

  it("searches by SHA-1 and lists the builds that used the file", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/search?type=artifacts");
    await user.click(await screen.findByRole("button", { name: "Advanced search" }));
    await user.click(screen.getByRole("tab", { name: "Checksum" }));
    const form = screen.getByRole("form", { name: "Checksum" });
    await user.selectOptions(within(form).getByRole("combobox", { name: "Algorithm" }), "sha1");
    await user.type(within(form).getByRole("textbox", { name: "Checksum" }), "abc");
    await user.click(within(form).getByRole("button", { name: "Search" }));
    expect(within(form).getByRole("alert")).toHaveTextContent("A SHA-1 checksum is 40 hexadecimal characters.");
    await user.clear(within(form).getByRole("textbox", { name: "Checksum" }));
    await user.type(within(form).getByRole("textbox", { name: "Checksum" }), DEMO_SHA1.toUpperCase());
    await user.click(within(form).getByRole("button", { name: "Search" }));
    expect(router.state.location.search).toBe(`?type=artifacts&adv=checksum&algo=sha1&sum=${DEMO_SHA1}`);
    expect(within(await results()).getByRole("link", { name: "demo-1.2.0.jar" })).toBeInTheDocument();
    const builds = screen.getByRole("region", { name: "Used by builds" });
    expect(within(builds).getByText("arsenal-backend #42")).toBeInTheDocument();
  });

  it("says when no build used the file or the builds cannot be read", async () => {
    const sum = "0".repeat(40);
    const { unmount } = renderApp(url({ kind: "checksum", algo: "sha1", sum }));
    expect(await screen.findByText("No artifacts match these criteria.")).toBeInTheDocument();
    expect(screen.getByText("No build used this file.")).toBeInTheDocument();
    unmount();
    server.use(http.get("*/artifactory/api/search/dependency", () => HttpResponse.json({ errors: [{ status: 500, message: "down" }] }, { status: 500 })));
    renderApp(url({ kind: "checksum", algo: "sha1", sum: DEMO_SHA1 }));
    await results();
    expect(screen.getByRole("alert")).toHaveTextContent("The builds that used this file could not be read.");
  });

  it("lists files with a mismatched checksum", async () => {
    let type: string | null = null;
    server.use(
      http.get("*/artifactory/api/search/badChecksum", ({ request }) => {
        type = new URL(request.url).searchParams.get("type");
        return HttpResponse.json({
          results: [{ uri: "/artifactory/api/storage/libs-release-local/com/example-1.0.jar", serverMd5: "aaa", clientMd5: "bbb" }],
        });
      }),
    );
    const user = userEvent.setup();
    const { router } = renderApp("/search?type=artifacts");
    await user.click(await screen.findByRole("button", { name: "Advanced search" }));
    await user.click(screen.getByRole("tab", { name: "Checksum" }));
    const form = screen.getByRole("form", { name: "Checksum" });
    await user.click(within(form).getByRole("switch", { name: "Only files whose uploaded checksum does not match" }));
    expect(within(form).queryByRole("textbox", { name: "Checksum" })).not.toBeInTheDocument();
    expect(within(form).queryByRole("option", { name: "SHA-256" })).not.toBeInTheDocument();
    await user.selectOptions(within(form).getByRole("combobox", { name: "Algorithm" }), "md5");
    await user.click(within(form).getByRole("button", { name: "Search" }));
    expect(router.state.location.search).toBe("?type=artifacts&adv=badChecksum&algo=md5");
    const region = await results();
    expect(type).toBe("md5");
    expect(within(region).getByRole("columnheader", { name: "Server ≠ uploaded" })).toBeInTheDocument();
    expect(within(region).getByText("aaa ≠ bbb")).toBeInTheDocument();
    expect(screen.getByText("MD5 mismatch")).toBeInTheDocument();
  });

  it("searches Maven coordinates and drops one with its chip", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(url({ kind: "gavc", g: "org.acme", a: "demo", v: "1.*" }));
    expect(within(await results()).getByRole("link", { name: "demo-1.2.0.jar" })).toBeInTheDocument();
    // The panel opens with the search in the URL filled in.
    expect(screen.getByRole("tab", { name: "Coordinates" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("textbox", { name: "Group" })).toHaveValue("org.acme");
    await user.click(screen.getByRole("button", { name: "Remove criterion Version: 1.*" }));
    expect(router.state.location.search).toBe("?type=artifacts&adv=gavc&g=org.acme&a=demo");
    expect(await screen.findByRole("textbox", { name: "Version" })).toHaveValue("");
  });

  it("asks for a group or artifact", async () => {
    const user = userEvent.setup();
    renderApp("/search?type=artifacts");
    await user.click(await screen.findByRole("button", { name: "Advanced search" }));
    await user.click(screen.getByRole("tab", { name: "Coordinates" }));
    const form = screen.getByRole("form", { name: "Coordinates" });
    await user.type(within(form).getByRole("textbox", { name: "Version" }), "1.0");
    await user.click(within(form).getByRole("button", { name: "Search" }));
    expect(within(form).getByRole("alert")).toHaveTextContent("Fill in a group or an artifact.");
  });

  it("searches by creation date", async () => {
    let query: URLSearchParams | undefined;
    server.use(
      http.get("*/artifactory/api/search/creation", ({ request }) => {
        query = new URL(request.url).searchParams;
      }),
    );
    const user = userEvent.setup();
    const { router } = renderApp("/search?type=artifacts");
    await user.click(await screen.findByRole("button", { name: "Advanced search" }));
    await user.click(screen.getByRole("tab", { name: "Dates" }));
    const form = screen.getByRole("form", { name: "Dates" });
    await user.type(within(form).getByLabelText("From"), "2026-11-03");
    await user.type(within(form).getByLabelText("To"), "2026-11-01");
    await user.click(within(form).getByRole("button", { name: "Search" }));
    expect(within(form).getByRole("alert")).toHaveTextContent("The from date is after the to date.");
    await user.clear(within(form).getByLabelText("From"));
    await user.type(within(form).getByLabelText("From"), "2026-11-01");
    await user.clear(within(form).getByLabelText("To"));
    await user.type(within(form).getByLabelText("To"), "2026-11-03");
    await user.click(within(form).getByRole("button", { name: "Search" }));
    expect(router.state.location.search).toBe("?type=artifacts&adv=dates&field=created&from=2026-11-01&to=2026-11-03");
    expect(within(await results()).getByRole("link", { name: "demo-1.2.0.jar" })).toBeInTheDocument();
    expect(query?.get("from")).toBe(String(dayStart("2026-11-01")));
    expect(query?.get("to")).toBe(String(dayEnd("2026-11-03")));
    expect(screen.getByText("Created from 2026-11-01")).toBeInTheDocument();
  });

  it("searches by download date with the last download shown", async () => {
    let fields: string | null = null;
    server.use(
      http.get("*/artifactory/api/search/dates", ({ request }) => {
        fields = new URL(request.url).searchParams.get("dateFields");
      }),
    );
    renderApp(url({ kind: "dates", field: "downloaded", from: "2026-11-19" }));
    const region = await results();
    expect(fields).toBe("lastDownloaded");
    const row = within(region).getByRole("link", { name: "demo-1.2.0.jar" }).closest("tr")!;
    expect(within(region).getByRole("columnheader", { name: "Last downloaded" })).toBeInTheDocument();
    expect(within(row).getAllByRole("cell")[5].textContent).toMatch(/2026/);
  });

  it("finds archives holding an entry", async () => {
    const user = userEvent.setup();
    renderApp("/search?type=artifacts");
    await user.click(await screen.findByRole("button", { name: "Advanced search" }));
    await user.click(screen.getByRole("tab", { name: "Archive entry" }));
    const form = screen.getByRole("form", { name: "Archive entry" });
    await user.click(within(form).getByRole("button", { name: "Search" }));
    expect(within(form).getByRole("alert")).toHaveTextContent("Enter an entry name.");
    await user.type(within(form).getByRole("textbox", { name: "Entry name" }), "*.class");
    await user.click(within(form).getByRole("button", { name: "Search" }));
    const region = await results();
    expect(within(region).getByText("org/acme/demo/Main.class")).toBeInTheDocument();
    expect(within(region).getByText("com/example/Example.class")).toBeInTheDocument();
    expect(within(region).getByText("3 results")).toBeInTheDocument();
  });

  it("lists files not downloaded since a day, never-downloaded ones too", async () => {
    let since: string | null = null;
    server.use(
      http.get("*/artifactory/api/search/usage", ({ request }) => {
        since = new URL(request.url).searchParams.get("notUsedSince");
      }),
    );
    renderApp(url({ kind: "usage", since: "2026-11-21" }));
    const region = await results();
    expect(since).toBe(String(dayStart("2026-11-21")));
    const demo = within(region).getByRole("link", { name: "demo-1.2.0.jar" }).closest("tr")!;
    expect(within(demo).getAllByRole("cell")[5].textContent).toMatch(/2026/);
    const example = within(region).getByRole("link", { name: "example-1.0.jar" }).closest("tr")!;
    expect(within(example).getAllByRole("cell")[5].textContent).toBe("Never");
  });

  it("narrows to the repository filter and the header project", async () => {
    let repos: (string | null)[] = [];
    server.use(
      http.get("*/artifactory/api/search/archive", ({ request }) => {
        repos.push(new URL(request.url).searchParams.get("repos"));
        return HttpResponse.json({ results: [] });
      }),
    );
    const user = userEvent.setup();
    const { unmount } = renderApp(url({ kind: "archive", entry: "x" }, "&repo=pypi-local"));
    expect(await screen.findByText("No artifacts in pypi-local match these criteria.")).toBeInTheDocument();
    expect(repos).toEqual(["pypi-local"]);
    await user.click(screen.getByRole("button", { name: "Search all repositories" }));
    expect(await screen.findByText("No artifacts match these criteria.")).toBeInTheDocument();
    expect(repos.at(-1)).toBeNull();
    unmount();
    repos = [];
    const scoped = renderApp(url({ kind: "archive", entry: "x" }, "&project=beta"));
    expect(await screen.findByText("No artifacts match these criteria.")).toBeInTheDocument();
    expect(repos).toEqual(["pypi-local"]);
    scoped.unmount();
    state.repos = state.repos.filter((r) => r.projectKey !== "beta");
    renderApp(url({ kind: "archive", entry: "x" }, "&project=beta"));
    expect(await screen.findByText("The project “beta” has no repositories yet.")).toBeInTheDocument();
  });

  it("shows a search error and retries", async () => {
    let calls = 0;
    server.use(
      http.get("*/artifactory/api/search/gavc", () => {
        calls += 1;
        return calls === 1 ? HttpResponse.json({ errors: [{ status: 500, message: "Index offline" }] }, { status: 500 }) : HttpResponse.json({ results: [] });
      }),
    );
    const user = userEvent.setup();
    renderApp(url({ kind: "gavc", a: "demo" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Index offline");
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("No artifacts match these criteria.")).toBeInTheDocument();
  });

  it("explains criteria in the URL that cannot run", async () => {
    renderApp("/search?type=artifacts&adv=checksum&algo=md5&sum=xyz");
    expect(await screen.findByText("An MD5 checksum is 32 hexadecimal characters.", { selector: "[role=alert] *" })).toBeInTheDocument();
  });

  it("starts a plain name search without the advanced criteria", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(url({ kind: "archive", entry: "*.class" }));
    await results();
    const input = within(screen.getByRole("search", { name: "Search" })).getByLabelText("Search for");
    await user.type(input, "example{Enter}");
    expect(router.state.location.search).toBe("?type=artifacts&q=example");
  });

  it("offers the panel only for artifacts", async () => {
    const user = userEvent.setup();
    renderApp("/search?type=builds&q=x");
    const form = await screen.findByRole("search", { name: "Search" });
    expect(screen.queryByRole("button", { name: "Advanced search" })).not.toBeInTheDocument();
    await user.selectOptions(within(form).getByRole("combobox", { name: "Search in" }), "artifacts");
    expect(screen.getByRole("button", { name: "Advanced search" })).toHaveAttribute("aria-expanded", "false");
  });

  it("works for non-admins", async () => {
    state.isAdmin = false;
    renderApp(url({ kind: "gavc", a: "demo" }));
    expect(within(await results()).getByRole("link", { name: "demo-1.2.0.jar" })).toBeInTheDocument();
  });

  it("renders Dutch strings", async () => {
    renderApp(url({ kind: "archive", entry: "*Main.class" }), "nl");
    const region = await screen.findByRole("region", { name: "Zoekresultaten" }, { timeout: 3000 });
    expect(within(region).getByRole("columnheader", { name: "Bestand" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Archiefbestand" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("button", { name: "Criterium Bevat *Main.class verwijderen" })).toBeInTheDocument();
  });
});
