import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { renderApp } from "../test/render";
import { docs, SECTION_INFO, SECTIONS } from "./content";

const firstPage = () => docs.sequence("en")[0];

describe("/docs", () => {
  it("is public and shows the landing text with a card per section", async () => {
    const { router } = renderApp("/docs");
    expect(await screen.findByRole("heading", { level: 1, name: "Arsenal documentation" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/docs");
    for (const id of SECTIONS) {
      expect(screen.getByRole("heading", { level: 3, name: SECTION_INFO[id].en.title })).toBeInTheDocument();
    }
    expect(screen.getByRole("navigation", { name: "Documentation sections" })).toBeInTheDocument();
  });

  it("follows the app language and switches it from the header", async () => {
    const user = userEvent.setup();
    renderApp("/docs", "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Arsenal-documentatie" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 3, name: "Aan de slag" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "English" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Arsenal documentation" })).toBeInTheDocument();
    expect(document.documentElement.lang).toBe("en");
  });

  it("renders an article with breadcrumbs and the section navigation", async () => {
    const page = firstPage();
    if (!page) return; // No section pages yet.
    renderApp(page.path);
    const crumbs = await screen.findByRole("navigation", { name: "Breadcrumbs" });
    expect(within(crumbs).getByText(page.title, { selector: "[aria-current]" })).toBeInTheDocument();
    const nav = screen.getByRole("navigation", { name: "Documentation sections" });
    expect(within(nav).getByRole("link", { name: page.title })).toHaveAttribute("aria-current", "page");
  });

  it("opens the first page of a section at /docs/<section>", async () => {
    const section = docs.nav("en").find((s) => s.pages.length);
    if (!section) return;
    const { router } = renderApp(`/docs/${section.id}`);
    await screen.findByRole("navigation", { name: "Breadcrumbs" });
    expect(router.state.location.pathname).toBe(section.pages[0].path);
  });

  it("shows a not-found page for unknown addresses", async () => {
    renderApp("/docs/artifacts/does-not-exist");
    expect(await screen.findByRole("heading", { level: 1, name: "Page not found" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Back to the documentation" })).toHaveAttribute("href", "/docs");
  });

  it("filters pages from the search box", async () => {
    const page = firstPage();
    if (!page) return;
    const user = userEvent.setup();
    renderApp("/docs");
    await user.type(await screen.findByRole("searchbox", { name: "Search the docs" }), page.title);
    const results = screen.getByRole("list", { name: "Search results" });
    expect(within(results).getAllByRole("link")[0]).toHaveTextContent(page.title);
    await user.type(screen.getByRole("searchbox"), " zzzqqq");
    expect(screen.getByRole("status")).toHaveTextContent("No pages match");
  });
});
