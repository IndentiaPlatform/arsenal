import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import { createQueryClient, Providers } from "../app/providers";
import { Markdown } from "./Markdown";
import {
  headingsOf,
  linksOf,
  parseFrontmatter,
  parseInline,
  parseMarkdown,
  safeHref,
  slugify,
  splitRow,
  type Block,
} from "./parser";

function show(source: string) {
  return render(
    <Providers client={createQueryClient()} locale="en">
      <MemoryRouter>
        <Markdown blocks={parseMarkdown(source)} />
      </MemoryRouter>
    </Providers>,
  );
}

describe("parseFrontmatter", () => {
  it("splits key/value lines from the body and unquotes values", () => {
    const fm = parseFrontmatter('---\ntitle: "Hello: world"\ndescription: A page\norder: 3\n---\n# Body\n');
    expect(fm).toEqual({
      data: { title: "Hello: world", description: "A page", order: "3" },
      body: "# Body\n",
      present: true,
    });
  });
  it("reports a missing block", () => {
    expect(parseFrontmatter("# Just a body").present).toBe(false);
  });
  it("accepts CRLF line endings", () => {
    expect(parseFrontmatter("---\r\ntitle: X\r\n---\r\nbody").data.title).toBe("X");
  });
});

describe("slugify", () => {
  it("follows GitHub's heading ids", () => {
    expect(slugify("Two backends, one web app")).toBe("two-backends-one-web-app");
    expect(slugify("Set me up: `npm`")).toBe("set-me-up-npm");
    expect(slugify("Rechten & rollen")).toBe("rechten--rollen");
    expect(slugify("Één ding")).toBe("één-ding");
  });
  it("numbers repeated headings", () => {
    const ids = headingsOf(parseMarkdown("## Setup\n\n## Setup\n\n## Setup")).map((h) => h.id);
    expect(ids).toEqual(["setup", "setup-1", "setup-2"]);
  });
});

describe("parseInline", () => {
  it("parses emphasis, code and links", () => {
    expect(parseInline("a **b** *c* _d_ ~~e~~ `f` [g](/docs/x/y)")).toEqual([
      { type: "text", value: "a " },
      { type: "strong", children: [{ type: "text", value: "b" }] },
      { type: "text", value: " " },
      { type: "em", children: [{ type: "text", value: "c" }] },
      { type: "text", value: " " },
      { type: "em", children: [{ type: "text", value: "d" }] },
      { type: "text", value: " " },
      { type: "del", children: [{ type: "text", value: "e" }] },
      { type: "text", value: " " },
      { type: "code", value: "f" },
      { type: "text", value: " " },
      { type: "link", href: "/docs/x/y", children: [{ type: "text", value: "g" }] },
    ]);
  });
  it("leaves code span contents and intraword underscores alone", () => {
    expect(parseInline("`**not bold**` snake_case_name")).toEqual([
      { type: "code", value: "**not bold**" },
      { type: "text", value: " snake_case_name" },
    ]);
  });
  it("nests emphasis and keeps lone asterisks", () => {
    expect(parseInline("**bold `code` and *it***")[0]).toMatchObject({ type: "strong" });
    expect(parseInline("2 * 3 * 4")).toEqual([{ type: "text", value: "2 * 3 * 4" }]);
  });
  it("handles escapes, autolinks and hard breaks", () => {
    expect(parseInline("\\*x\\*")).toEqual([{ type: "text", value: "*x*" }]);
    expect(parseInline("<https://example.org>")).toEqual([
      { type: "link", href: "https://example.org", children: [{ type: "text", value: "https://example.org" }] },
    ]);
    expect(parseInline("a  \nb")).toEqual([
      { type: "text", value: "a" },
      { type: "break" },
      { type: "text", value: "b" },
    ]);
    expect(parseInline("a\nb")).toEqual([{ type: "text", value: "a b" }]);
  });
  it("parses links with anchors, parentheses and bold text", () => {
    expect(parseInline("[**Set me up**](/docs/getting-started/set-me-up#maven)")).toEqual([
      {
        type: "link",
        href: "/docs/getting-started/set-me-up#maven",
        children: [{ type: "strong", children: [{ type: "text", value: "Set me up" }] }],
      },
    ]);
    expect(parseInline("[w](https://en.wikipedia.org/wiki/A_(b))")[0]).toMatchObject({
      href: "https://en.wikipedia.org/wiki/A_(b)",
    });
  });
});

describe("parseMarkdown", () => {
  it("parses headings, paragraphs and rules", () => {
    const blocks = parseMarkdown("# Title\n\nOne\ntwo\n\n---\n\n#### Deep ###");
    expect(blocks.map((b) => b.type)).toEqual(["heading", "paragraph", "hr", "heading"]);
    expect(blocks[0]).toMatchObject({ level: 1, id: "title", text: "Title" });
    expect(blocks[3]).toMatchObject({ level: 4, text: "Deep" });
  });

  it("parses fenced code with a language and keeps its contents verbatim", () => {
    const [code] = parseMarkdown("```bash\ncurl -u me <url>\n  **x**\n```");
    expect(code).toEqual({ type: "code", lang: "bash", value: "curl -u me <url>\n  **x**" });
    expect(parseMarkdown("~~~\nplain\n~~~")[0]).toEqual({ type: "code", lang: "", value: "plain" });
  });

  it("parses nested, tight and loose lists", () => {
    const [list] = parseMarkdown("1. First\n2. Second\n   - inner a\n   - inner b\n3. Third") as [
      Extract<Block, { type: "list" }>,
    ];
    expect(list).toMatchObject({ type: "list", ordered: true, start: 1, tight: true });
    expect(list.items).toHaveLength(3);
    expect(list.items[1][1]).toMatchObject({ type: "list", ordered: false });
    expect((list.items[1][1] as Extract<Block, { type: "list" }>).items).toHaveLength(2);

    const [two] = parseMarkdown("- a\n  - b\n    - c\n- d") as [Extract<Block, { type: "list" }>];
    expect(two.items).toHaveLength(2);
    const b = two.items[0][1] as Extract<Block, { type: "list" }>;
    expect(b.items[0][1]).toMatchObject({ type: "list" });

    const [loose] = parseMarkdown("- a\n\n- b") as [Extract<Block, { type: "list" }>];
    expect(loose.tight).toBe(false);
    expect(parseMarkdown("3. three\n4. four")[0]).toMatchObject({ start: 3 });
  });

  it("keeps code blocks inside list items", () => {
    const [list] = parseMarkdown("1. Run:\n\n   ```sh\n   make\n   ```\n2. Done") as [Extract<Block, { type: "list" }>];
    expect(list.items).toHaveLength(2);
    expect(list.items[0][1]).toEqual({ type: "code", lang: "sh", value: "make" });
  });

  it("ends a list at a following paragraph", () => {
    expect(parseMarkdown("- a\n- b\n\nAfter").map((b) => b.type)).toEqual(["list", "paragraph"]);
  });

  it("parses GFM tables with alignment, escaped pipes and code", () => {
    const [table] = parseMarkdown("| A | B | C |\n|:--|:-:|--:|\n| `a|b` | x \\| y | **z** |\n| short |") as [
      Extract<Block, { type: "table" }>,
    ];
    expect(table.align).toEqual(["left", "center", "right"]);
    expect(table.rows[0][0]).toEqual([{ type: "code", value: "a|b" }]);
    expect(table.rows[0][1]).toEqual([{ type: "text", value: "x | y" }]);
    expect(table.rows[1]).toHaveLength(3);
    expect(splitRow("a | b")).toEqual(["a", "b"]);
  });

  it("does not treat a pipe line without a delimiter row as a table", () => {
    expect(parseMarkdown("a | b\nc | d")[0].type).toBe("paragraph");
  });

  it("parses blockquotes and recognises callouts in both languages", () => {
    const [note, letOp, warn, plain] = parseMarkdown(
      "> **Note:** read this\n> second line\n\n> **Let op:** lees dit\n\n> **Warning:** careful\n\n> quoted\n>\n> more",
    );
    expect(note).toMatchObject({ type: "quote", callout: "note" });
    expect(letOp).toMatchObject({ type: "quote", callout: "note" });
    expect(warn).toMatchObject({ type: "quote", callout: "warning" });
    expect(plain).toMatchObject({ type: "quote", callout: null });
    expect((plain as Extract<Block, { type: "quote" }>).children).toHaveLength(2);
  });

  it("lists every link, including those in tables, lists and quotes", () => {
    const blocks = parseMarkdown("[a](/docs/a/b)\n\n- [c](/docs/c/d)\n\n| x |\n|---|\n| [e](/e) |\n\n> [f](#g)");
    expect(linksOf(blocks)).toEqual(["/docs/a/b", "/docs/c/d", "/e", "#g"]);
  });
});

describe("safeHref", () => {
  it("allows web, mail, absolute and anchor links only", () => {
    expect(safeHref("https://indentia.ai")).toBe("https://indentia.ai");
    expect(safeHref("/docs/a/b#c")).toBe("/docs/a/b#c");
    expect(safeHref("#c")).toBe("#c");
    expect(safeHref("mailto:a@b.c")).toBe("mailto:a@b.c");
    expect(safeHref("javascript:alert(1)")).toBeNull();
    expect(safeHref("JaVaScRiPt:alert(1)")).toBeNull();
    expect(safeHref("data:text/html,<script>")).toBeNull();
    expect(safeHref("//evil.example")).toBeNull();
    expect(safeHref("/\\evil.example")).toBeNull();
  });
});

describe("<Markdown>", () => {
  it("renders raw HTML as text, never as elements", () => {
    const { container } = show(
      '<script>alert("x")</script>\n\nInline <img src=x onerror=alert(1)> and <b>bold</b>\n\n| h |\n|---|\n| <script>t</script> |',
    );
    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("b")).toBeNull();
    expect(screen.getByText('<script>alert("x")</script>')).toBeInTheDocument();
    expect(screen.getByText(/<img src=x onerror=alert\(1\)>/)).toBeInTheDocument();
    expect(screen.getByText("<script>t</script>")).toBeInTheDocument();
  });

  it("does not render unsafe link targets as links", () => {
    const { container } = show("[click](javascript:alert(1)) [ok](/docs/a/b)");
    expect(screen.queryByRole("link", { name: "click" })).toBeNull();
    expect(screen.getByText("click")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "ok" })).toHaveAttribute("href", "/docs/a/b");
    expect(container.innerHTML).not.toContain("javascript:");
  });

  it("opens external links in a new tab without a referrer", () => {
    show("[site](https://indentia.ai)");
    const link = screen.getByRole("link", { name: "site" });
    expect(link).toHaveAttribute("target", "_blank");
    expect(link).toHaveAttribute("rel", "noreferrer noopener");
  });

  it("gives headings anchor ids and renders lists, tables and callouts", () => {
    const { container } = show(
      "## First steps\n\n1. one\n2. two\n   - nested\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n> **Note:** heads up",
    );
    expect(screen.getByRole("heading", { level: 2, name: /First steps/ })).toHaveAttribute("id", "first-steps");
    expect(screen.getByRole("link", { name: "Link to this section" })).toHaveAttribute("href", "#first-steps");
    const ol = container.querySelector("ol")!;
    expect(within(ol).getAllByRole("listitem")).toHaveLength(3);
    expect(ol.querySelector("li > ul > li")?.textContent).toBe("nested");
    expect(ol.querySelector("p")).toBeNull(); // tight list
    expect(screen.getByRole("table")).toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: "A" })).toBeInTheDocument();
    expect(container.querySelector(".docs-table")).not.toBeNull();
    expect(container.querySelector('.docs-callout[data-kind="note"]')?.textContent).toContain("heads up");
  });

  it("copies a code block to the clipboard", async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    show("```bash\necho hi\n```");
    expect(screen.getByText("bash")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Copy code to clipboard" }));
    expect(writeText).toHaveBeenCalledWith("echo hi");
    expect(await screen.findByText("Copied")).toBeInTheDocument();
  });
});
