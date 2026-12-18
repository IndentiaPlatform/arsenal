import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";

// Thursday 17 December 2026, 14:30 local time. Only `Date` is faked, so user events keep their timers.
const NOW = new Date(2026, 11, 17, 14, 30);
const QUESTION = "python packages groter dan 10 MB van vorige week";
const ROWS = [
  {
    repo: "pypi-local",
    path: "requests/2.32.0",
    name: "requests-2.32.0.tar.gz",
    size: 12 * 1024 ** 2,
    created: "2026-12-15T09:00:00.000Z",
    created_by: "leon",
  },
  { repo: "pypi-local", path: ".", name: "big-0.1.whl", size: 40 * 1024 ** 2, created: "2026-12-12T09:00:00.000Z" },
];

/** Answers every AQL query with `rows` (or the given status) and records the query texts. */
function aqlServer(rows: unknown[] = ROWS, status = 200) {
  const queries: string[] = [];
  server.use(
    http.post("*/artifactory/api/search/aql", async ({ request }) => {
      queries.push(await request.text());
      if (status !== 200) return HttpResponse.json({ errors: [{ status, message: "AQL engine offline" }] }, { status });
      return HttpResponse.json({ results: rows, range: { start_pos: 0, end_pos: rows.length, total: rows.length } });
    }),
  );
  return queries;
}
const criteria = () => screen.findByRole("list", { name: "Understood as:" }, { timeout: 3000 });
const nlUrl = (q: string, extra = "") => `/search?type=artifacts&nl=${encodeURIComponent(q)}${extra}`;

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
});
afterEach(() => vi.useRealTimers());

describe("natural-language search page", () => {
  it("reads the question while typing, runs it and shows the criteria as removable chips", async () => {
    const queries = aqlServer();
    const user = userEvent.setup();
    const { router } = renderApp("/search?type=artifacts");
    const form = await screen.findByRole("search", { name: "Search" });
    await user.click(within(form).getByRole("radio", { name: "Natural language" }));
    const input = within(form).getByRole("textbox", { name: "Describe what you are looking for" });
    await user.type(input, QUESTION);

    // The live reading, before anything runs.
    const reading = within(form).getByText("Understood as:").parentElement as HTMLElement;
    expect(reading).toHaveAttribute("aria-live", "polite");
    expect(within(reading).getByText("Format: PyPI")).toBeInTheDocument();
    expect(within(reading).getByText("Size > 10 MB")).toBeInTheDocument();
    expect(within(reading).getByText("Uploaded: last 7 days")).toBeInTheDocument();
    expect(queries).toEqual([]);

    await user.keyboard("{Enter}");
    expect(new URLSearchParams(router.state.location.search).get("nl")).toBe(QUESTION);
    const region = await screen.findByRole("region", { name: "Search results" }, { timeout: 3000 });
    expect(within(region).getByRole("link", { name: "requests-2.32.0.tar.gz" })).toBeInTheDocument();
    expect(within(region).getByRole("link", { name: "big-0.1.whl" })).toBeInTheDocument();
    expect(within(region).getByText("2 results")).toBeInTheDocument();
    expect(within(region).getByText("· leon")).toBeInTheDocument();

    // One AQL query with the criteria the chips show; the format became the PyPI repositories.
    expect(queries).toHaveLength(1);
    expect(queries[0]).toContain('{"repo":"pypi-local"}');
    expect(queries[0]).toContain('{"size":{"$gt":10485760}}');
    expect(queries[0]).toContain(`{"created":{"$gte":"${new Date(2026, 11, 10, 14, 30).toISOString()}"}}`);

    const chips = await criteria();
    expect(
      within(chips)
        .getAllByRole("listitem")
        .map((li) => li.textContent),
    ).toEqual(["Format: PyPI", "Size > 10 MB", "Uploaded: last 7 days"]);
    await user.click(within(chips).getByRole("button", { name: "Remove criterion Size > 10 MB" }));
    expect(new URLSearchParams(router.state.location.search).get("nl")).toBe("python packages van vorige week");
    expect(within(form).getByRole("textbox", { name: "Describe what you are looking for" })).toHaveValue(
      "python packages van vorige week",
    );
    await waitFor(() => expect(queries).toHaveLength(2));
    expect(queries[1]).not.toContain('{"size":');

    // The same criteria in the AQL editor; combined criteria have no single advanced form.
    expect(screen.getByRole("link", { name: "Edit as AQL query" }).getAttribute("href")).toMatch(
      /^\/search\/aql\?query=items\.find/,
    );
    expect(screen.queryByRole("button", { name: "Open in advanced search" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear criteria" }));
    expect(router.state.location.search).toBe("?type=artifacts");
    expect(await screen.findByText("What are you looking for?")).toBeInTheDocument();
  });

  it("opens criteria that fit one form in the advanced search", async () => {
    aqlServer();
    const user = userEvent.setup();
    const { router } = renderApp(nlUrl("build.name=arsenal-backend met licentie apache"));
    const chips = await criteria();
    expect(
      within(chips)
        .getAllByRole("listitem")
        .map((li) => li.textContent),
    ).toEqual(["build.name = arsenal-backend", "License: apache"]);
    await user.click(await screen.findByRole("button", { name: "Open in advanced search" }));
    expect(router.state.location.search).toBe(
      "?type=artifacts&adv=prop&p=build.name%3Darsenal-backend&p=license%3Dapache",
    );
  });

  it("tells a question it did not understand apart from no results and a failed request", async () => {
    aqlServer([]);
    const first = renderApp(nlUrl("show me all the"));
    expect(await screen.findByText("Question not understood")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Edit as AQL query" })).not.toBeInTheDocument();
    first.unmount();

    const second = renderApp(nlUrl("jars groter dan banana"));
    expect(await screen.findByText("No results", {}, { timeout: 3000 })).toBeInTheDocument();
    expect(
      screen.getByText("No artifact matches all of these criteria. Remove a criterion to widen the search."),
    ).toBeInTheDocument();
    expect(
      screen.getByText("“groter dan banana” was skipped: no size recognised. Write it like “larger than 10 MB”."),
    ).toBeInTheDocument();
    second.unmount();

    aqlServer([], 500);
    renderApp(nlUrl("jars"));
    expect(await screen.findByRole("alert", {}, { timeout: 3000 })).toHaveTextContent("AQL engine offline");
    expect(screen.getByRole("button", { name: "Retry" })).toBeInTheDocument();
  });

  it("says when no repository has the asked format", async () => {
    const queries = aqlServer();
    renderApp(nlUrl("conan packages"));
    expect(await screen.findByText("No repository of this format", {}, { timeout: 3000 })).toBeInTheDocument();
    expect(screen.getByText("There is no Conan repository in this scope, so nothing can match.")).toBeInTheDocument();
    expect(queries).toEqual([]);
  });

  it("runs a Dutch example question at once", async () => {
    const queries = aqlServer();
    const user = userEvent.setup();
    const { router } = renderApp("/search?type=artifacts", "nl");
    const form = await screen.findByRole("search", { name: "Zoeken" });
    await user.click(within(form).getByRole("radio", { name: "Gewone taal" }));
    const examples = within(form).getByRole("group", { name: "Voorbeelden:" });
    expect(within(examples).getAllByRole("button")).toHaveLength(6);
    await user.click(
      within(examples).getByRole("button", { name: "artefacten in repo libs-release zonder downloads" }),
    );
    expect(new URLSearchParams(router.state.location.search).get("nl")).toBe(
      "artefacten in repo libs-release zonder downloads",
    );
    const chips = await screen.findByRole("list", { name: "Begrepen als:" }, { timeout: 3000 });
    expect(
      within(chips)
        .getAllByRole("listitem")
        .map((li) => li.textContent),
    ).toEqual(["Repository bevat: libs-release", "Nooit gedownload"]);
    await waitFor(() => expect(queries).toHaveLength(1));
    expect(queries[0]).toContain('{"stat.downloads":{"$eq":null}}');
    expect(queries[0]).toContain('{"repo":{"$match":"*libs-release*"}}');
  });
});
