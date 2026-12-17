import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { AqlParseError, parseAql, runAql } from "../mocks/aql";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { AQL_EXAMPLES, aqlCell, aqlColumns, aqlDomain, isQueryError } from "./aql";

const JARS = 'items.find({"repo":"libs-release-local","name":{"$match":"*.jar"}}).include("repo","path","name","size")';
const url = (query: string, extra = "") => `/search/aql?query=${encodeURIComponent(query)}${extra}`;
const results = () => screen.findByRole("region", { name: "Query results" }, { timeout: 3000 });

describe("AQL model", () => {
  it("reads the domain of a query", () => {
    expect(aqlDomain('items.find({"repo":"x"})')).toBe("items");
    expect(aqlDomain("  Builds.find()")).toBe("builds");
    expect(aqlDomain("entries.find ({})")).toBe("entries");
    expect(aqlDomain("releases.find()")).toBeUndefined();
    expect(aqlDomain("")).toBeUndefined();
    for (const [d, q] of Object.entries(AQL_EXAMPLES)) expect(aqlDomain(q)).toBe(d);
  });

  it("builds columns from the returned fields in first-seen order", () => {
    expect(aqlColumns([{ repo: "a", name: "b" }, { name: "c", size: 1 }, null, ["x"]])).toEqual(["repo", "name", "size"]);
    expect(aqlColumns([])).toEqual([]);
  });

  it("formats cells", () => {
    expect(aqlCell(undefined)).toBe("—");
    expect(aqlCell("")).toBe("—");
    expect(aqlCell(12)).toBe("12");
    expect(aqlCell(false)).toBe("false");
    expect(aqlCell([{ key: "a", value: "1" }, { key: "b" }])).toBe("a=1, b");
    expect(aqlCell({ x: 1 })).toBe('{"x":1}');
  });

  it("tells query errors from outages", () => {
    expect(isQueryError(400)).toBe(true);
    expect(isQueryError(422)).toBe(true);
    expect(isQueryError(500)).toBe(false);
    expect(isQueryError(undefined)).toBe(false);
  });
});

describe("AQL mock evaluator", () => {
  const rows = [
    { repo: "a", name: "x.jar", size: 3, properties: [{ key: "k", value: "v" }] },
    { repo: "a", name: "y.pom", size: 1 },
    { repo: "b", name: "z.jar", size: 2 },
  ];

  it("parses find, include, sort, offset and limit", () => {
    expect(parseAql('items.find({"repo":"a"}).include("name").sort({"$desc":["size"]}).offset(1).limit(2)')).toEqual({
      domain: "items",
      criteria: { repo: "a" },
      include: ["name"],
      sort: { dir: "desc", fields: ["size"] },
      offset: 1,
      limit: 2,
    });
    expect(parseAql("builds.find()").criteria).toEqual({});
  });

  it("refuses broken queries", () => {
    expect(() => parseAql("select *")).toThrow(AqlParseError);
    expect(() => parseAql("items.find({")).toThrow(AqlParseError);
    expect(() => parseAql("items.find({repo:a})")).toThrow(AqlParseError);
    expect(() => parseAql("items.find().limit(-1)")).toThrow(AqlParseError);
    expect(() => parseAql("items.find().bogus()")).toThrow(AqlParseError);
    expect(() => parseAql("items.find() trailing")).toThrow(AqlParseError);
  });

  it("filters, sorts, pages and projects", () => {
    const run = (q: string) => runAql(parseAql(q), rows);
    expect(run('items.find({"name":{"$match":"*.jar"}})').results.map((r) => r.name)).toEqual(["x.jar", "z.jar"]);
    expect(run('items.find({"$or":[{"repo":"b"},{"size":{"$eq":1}}]})').results.map((r) => r.name)).toEqual(["y.pom", "z.jar"]);
    expect(run('items.find({"repo":{"$ne":"a"}})').results).toHaveLength(1);
    expect(run('items.find({"name":{"$nmatch":"*.jar"}})').results.map((r) => r.name)).toEqual(["y.pom"]);
    expect(run('items.find({"name":{"$gt":"y"}})').results.map((r) => r.name)).toEqual(["y.pom", "z.jar"]);
    expect(run('items.find({"name":{"$lt":"y"}})').results.map((r) => r.name)).toEqual(["x.jar"]);
    expect(run('items.find({"name":{"$bogus":"y"}})').results).toEqual([]);
    const sorted = run('items.find().sort({"$asc":["size"]}).offset(1).limit(1).include("name","property")');
    expect(sorted).toEqual({ results: [{ name: "z.jar" }], range: { start_pos: 1, end_pos: 2, total: 3, limit: 1 } });
    expect(run('items.find({"repo":"a"}).include("name","property")').results[0]).toEqual({ name: "x.jar", properties: [{ key: "k", value: "v" }] });
    expect(run('items.find({"repo":"a"})').results[0]).not.toHaveProperty("properties");
  });
});

describe("AQL page", () => {
  it("prompts for a query and is linked from the search page", async () => {
    const user = userEvent.setup();
    renderApp("/search?project=alpha");
    await user.click(await screen.findByRole("link", { name: "AQL query" }));
    expect(await screen.findByRole("heading", { name: "AQL query" })).toBeInTheDocument();
    expect(screen.getByText("Write a query")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Back to search" })).toHaveAttribute("href", "/search?project=alpha");
  });

  it("asks for a query when Run is pressed on an empty editor", async () => {
    const user = userEvent.setup();
    renderApp("/search/aql");
    await user.click(await screen.findByRole("button", { name: "Run" }));
    const editor = screen.getByRole("textbox", { name: "Query" });
    expect(editor).toHaveAttribute("aria-invalid", "true");
    expect(editor).toHaveAccessibleDescription(/Enter a query to run\./);
    expect(editor).toHaveFocus();
    await user.type(editor, "x");
    expect(editor).not.toHaveAttribute("aria-invalid");
  });

  it("inserts an example, shows its domain and runs it with Ctrl+Enter", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/search/aql");
    await user.click(await screen.findByRole("button", { name: "Insert example query for Builds" }));
    const editor = screen.getByRole("textbox", { name: "Query" });
    expect(editor).toHaveValue(AQL_EXAMPLES.builds);
    expect(editor).toHaveFocus();
    expect(screen.getByText("Builds", { selector: "[data-slot=badge]" })).toBeInTheDocument();
    await user.keyboard("{Control>}{Enter}{/Control}");
    const region = await results();
    expect(router.state.location.search).toContain("query=builds.find");
    const headers = within(region).getAllByRole("columnheader").map((h) => h.textContent);
    expect(headers).toEqual(["name", "number", "created"]);
    // Sorted by created, newest first.
    expect(within(region).getAllByRole("row")[1]).toHaveTextContent("nightly");
    expect(within(region).getByText("Results 1–3 of 3")).toBeInTheDocument();
  });

  it("warns about an unknown domain while typing", async () => {
    const user = userEvent.setup();
    renderApp("/search/aql");
    await user.type(await screen.findByRole("textbox", { name: "Query" }), "releases");
    expect(screen.getByText(/No known domain yet/)).toBeInTheDocument();
  });

  it("builds the table from the returned fields and shows the raw JSON", async () => {
    const user = userEvent.setup();
    renderApp(url(JARS));
    const region = await results();
    expect(within(region).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["repo", "path", "name", "size"]);
    expect(within(region).getByRole("cell", { name: "demo-1.2.0.jar" })).toBeInTheDocument();
    expect(within(region).queryByRole("cell", { name: "example-1.0.pom" })).not.toBeInTheDocument();
    const json = within(region).getByRole("tab", { name: "JSON" });
    json.focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(json).toHaveAttribute("aria-selected", "true"));
    const raw = within(region).getByLabelText("JSON", { selector: "pre" });
    expect(JSON.parse(raw.textContent ?? "")).toMatchObject({ range: { start_pos: 0 }, results: expect.arrayContaining([expect.objectContaining({ name: "demo-1.2.0.jar" })]) });
    await user.click(within(region).getByRole("button", { name: "Zoom in" }));
    expect(raw).toHaveStyle({ fontSize: `${0.8125 * 1.1}rem` });
  });

  it("sends the editor text as a plain-text body and re-runs the same query", async () => {
    const bodies: string[] = [];
    server.use(
      http.post("*/artifactory/api/search/aql", async ({ request }) => {
        expect(request.headers.get("Content-Type")).toBe("text/plain");
        bodies.push(await request.text());
        return HttpResponse.json({ results: [{ name: "a" }], range: { start_pos: 0, end_pos: 1, total: 1 } });
      }),
    );
    const user = userEvent.setup();
    renderApp(url("items.find()"));
    await results();
    await user.click(screen.getByRole("button", { name: "Run" }));
    await waitFor(() => expect(bodies).toEqual(["items.find()", "items.find()"]));
  });

  it("pages long results 25 at a time with the server's range", async () => {
    server.use(
      http.post("*/artifactory/api/search/aql", () =>
        HttpResponse.json({
          results: Array.from({ length: 30 }, (_, i) => ({ name: `f-${String(i + 1).padStart(2, "0")}` })),
          range: { start_pos: 10, end_pos: 40, total: 120, limit: 30 },
        }),
      ),
    );
    const user = userEvent.setup();
    renderApp(url("items.find().offset(10).limit(30)"));
    const region = await results();
    expect(within(region).getByText("Results 11–40 of 120")).toBeInTheDocument();
    expect(within(region).getAllByRole("row")).toHaveLength(26);
    await user.click(within(region).getByRole("link", { name: /2/ }));
    await waitFor(() => expect(within(region).getAllByRole("row")).toHaveLength(6));
    expect(within(region).getByRole("cell", { name: "f-30" })).toBeInTheDocument();
  });

  it("shows the empty state", async () => {
    renderApp(url('items.find({"repo":"nothing-here"})'));
    expect(await screen.findByText("No results")).toBeInTheDocument();
    expect(screen.getByText("The query ran but matched nothing you may read.")).toBeInTheDocument();
  });

  it("shows the server's parse error without a retry", async () => {
    renderApp(url("items.find({repo:x})"));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("The query could not be run");
    expect(alert).toHaveTextContent("Invalid JSON");
    expect(within(alert).queryByRole("button", { name: "Retry" })).not.toBeInTheDocument();
  });

  it("shows other errors with a retry", async () => {
    let calls = 0;
    server.use(
      http.post("*/artifactory/api/search/aql", () => {
        calls++;
        return calls === 1 ? HttpResponse.json({ errors: [{ status: 500, message: "Storage offline" }] }, { status: 500 }) : HttpResponse.json({ results: [{ name: "ok" }] });
      }),
    );
    const user = userEvent.setup();
    renderApp(url("items.find()"));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Storage offline");
    await user.click(within(alert).getByRole("button", { name: "Retry" }));
    expect(within(await results()).getByRole("cell", { name: "ok" })).toBeInTheDocument();
    // No range from the server: the count is the rows returned.
    expect(screen.getByText("Results 1–1 of 1")).toBeInTheDocument();
  });

  it("works for non-admins without admin actions", async () => {
    state.isAdmin = false;
    renderApp(url(JARS));
    expect(within(await results()).getByRole("cell", { name: "demo-1.2.0.jar" })).toBeInTheDocument();
    expect(screen.getByText(/Results only include what you may read/)).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Administration" })).not.toBeInTheDocument();
  });

  it("renders Dutch strings", async () => {
    renderApp(url(JARS), "nl");
    expect(await screen.findByRole("region", { name: "Queryresultaten" }, { timeout: 3000 })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Uitvoeren" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Tabel" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("button", { name: "Voorbeeldquery voor Archiefitems invoegen" })).toBeInTheDocument();
  });
});
