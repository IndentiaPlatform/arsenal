/**
 * A small Markdown parser for the documentation subset: headings, paragraphs,
 * emphasis, inline code, links, (nested) lists, GFM tables, fenced code,
 * blockquotes (callouts) and rules. It builds a tree that `Markdown.tsx`
 * renders as React elements, so no source text ever reaches the DOM as HTML:
 * `<script>` in a page is shown as text.
 */

export type Inline =
  | { type: "text"; value: string }
  | { type: "code"; value: string }
  | { type: "strong"; children: Inline[] }
  | { type: "em"; children: Inline[] }
  | { type: "del"; children: Inline[] }
  | { type: "link"; href: string; children: Inline[] }
  | { type: "break" };

export type Align = "left" | "center" | "right" | null;
export type Callout = "note" | "warning" | "tip";

export type Block =
  | { type: "heading"; level: number; id: string; text: string; children: Inline[] }
  | { type: "paragraph"; children: Inline[] }
  | { type: "code"; lang: string; value: string }
  | { type: "quote"; callout: Callout | null; children: Block[] }
  | { type: "list"; ordered: boolean; start: number; tight: boolean; items: Block[][] }
  | { type: "table"; align: Align[]; head: Inline[][]; rows: Inline[][][] }
  | { type: "hr" };

export type Heading = { level: number; id: string; text: string };

export type Frontmatter = { data: Record<string, string>; body: string; present: boolean };

/** Splits a leading `---` block of `key: value` lines from the body. */
export function parseFrontmatter(source: string): Frontmatter {
  const text = source.replace(/^\uFEFF/, "").replace(/\r\n?/g, "\n");
  const m = /^---\n([\s\S]*?)\n---[ \t]*(?:\n|$)/.exec(text);
  if (!m) return { data: {}, body: text, present: false };
  const data: Record<string, string> = {};
  for (const line of m[1].split("\n")) {
    const kv = /^([A-Za-z][\w-]*)\s*:\s*(.*)$/.exec(line);
    if (!kv) continue;
    let value = kv[2].trim();
    if (/^(["']).*\1$/.test(value) && value.length >= 2) value = value.slice(1, -1);
    data[kv[1]] = value;
  }
  return { data, body: text.slice(m[0].length), present: true };
}

/** GitHub-style heading slug: lower case, punctuation dropped, spaces to hyphens. */
export function slugify(text: string): string {
  return text
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{M}\p{N}\p{Pc} -]/gu, "")
    .replace(/ /g, "-");
}

/** Unique ids within one document, as GitHub numbers repeated headings. */
export class Slugger {
  private used = new Set<string>();
  slug(text: string): string {
    const base = slugify(text) || "section";
    let id = base;
    for (let n = 1; this.used.has(id); n++) id = `${base}-${n}`;
    this.used.add(id);
    return id;
  }
}

/** Plain text of inline content (heading ids, the table of contents, search). */
export function plainText(nodes: Inline[]): string {
  return nodes
    .map((n) => (n.type === "text" || n.type === "code" ? n.value : n.type === "break" ? " " : plainText(n.children)))
    .join("");
}

// ---------------------------------------------------------------- inline

const PUNCT = /[!-/:-@[-`{-~]/;

/** Index just past the closing backtick run for an opening run at `i`, or -1. */
function codeSpanEnd(src: string, i: number): { end: number; ticks: number } | null {
  let ticks = 0;
  while (src[i + ticks] === "`") ticks++;
  let j = i + ticks;
  while (j < src.length) {
    const k = src.indexOf("`", j);
    if (k < 0) return null;
    let run = 0;
    while (src[k + run] === "`") run++;
    if (run === ticks) return { end: k + run, ticks };
    j = k + run;
  }
  return null;
}

/** Position of the closing `delim` for an opener ending at `from`, skipping code spans and escapes. */
function findCloser(src: string, from: number, delim: string): number {
  const single = delim.length === 1;
  let i = from;
  while (i < src.length) {
    const c = src[i];
    if (c === "\\") {
      i += 2;
      continue;
    }
    if (c === "`") {
      const span = codeSpanEnd(src, i);
      i = span ? span.end : i + 1;
      continue;
    }
    if (src.startsWith(delim, i)) {
      if (single && src[i + 1] === delim) {
        // A double run inside single emphasis (`*a **b** c*`): step over it.
        let run = 0;
        while (src[i + run] === delim) run++;
        if (run % 2 === 1 && /\S/.test(src[i - 1] ?? "")) return i + run - 1;
        i += run;
        continue;
      }
      const before = src[i - 1] ?? "";
      const after = src[i + delim.length] ?? "";
      const intraword = delim[0] === "_" && /[\p{L}\p{N}]/u.test(after);
      if (i > from && /\S/.test(before) && !intraword) return i;
    }
    i++;
  }
  return -1;
}

/** Index of the `]` closing a `[` at `i`, honouring nesting, code spans and escapes. */
function closingBracket(src: string, i: number): number {
  let depth = 0;
  for (let j = i; j < src.length; j++) {
    const c = src[j];
    if (c === "\\") {
      j++;
    } else if (c === "`") {
      const span = codeSpanEnd(src, j);
      if (span) j = span.end - 1;
    } else if (c === "[") {
      depth++;
    } else if (c === "]") {
      depth--;
      if (depth === 0) return j;
    }
  }
  return -1;
}

/** Parses `(dest "title")` starting at `i` (the `(`). */
function linkDestination(src: string, i: number): { href: string; end: number } | null {
  let j = i + 1;
  while (src[j] === " ") j++;
  let href = "";
  if (src[j] === "<") {
    const close = src.indexOf(">", j);
    if (close < 0) return null;
    href = src.slice(j + 1, close);
    j = close + 1;
  } else {
    let depth = 0;
    const start = j;
    for (; j < src.length; j++) {
      const c = src[j];
      if (c === "\\") {
        j++;
        continue;
      }
      if (c === "(") depth++;
      else if (c === ")") {
        if (depth === 0) break;
        depth--;
      } else if (/\s/.test(c)) break;
    }
    href = src.slice(start, j).replace(/\\([!-/:-@[-`{-~])/g, "$1");
  }
  while (src[j] === " ") j++;
  const quote = src[j];
  if (quote === '"' || quote === "'") {
    const close = src.indexOf(quote, j + 1);
    if (close < 0) return null;
    j = close + 1;
    while (src[j] === " ") j++;
  }
  if (src[j] !== ")") return null;
  return { href, end: j + 1 };
}

export function parseInline(src: string): Inline[] {
  const out: Inline[] = [];
  let text = "";
  const flush = () => {
    if (text) out.push({ type: "text", value: text });
    text = "";
  };
  const push = (node: Inline) => {
    flush();
    out.push(node);
  };
  let i = 0;
  while (i < src.length) {
    const c = src[i];
    if (c === "\\") {
      const next = src[i + 1];
      if (next === "\n") {
        push({ type: "break" });
        i += 2;
        continue;
      }
      if (next !== undefined && PUNCT.test(next)) {
        text += next;
        i += 2;
        continue;
      }
      text += c;
      i++;
      continue;
    }
    if (c === "\n") {
      if (/ {2,}$/.test(text)) {
        text = text.replace(/ +$/, "");
        push({ type: "break" });
      } else {
        text = text.replace(/ +$/, "") + " ";
      }
      i++;
      while (src[i] === " ") i++;
      continue;
    }
    if (c === "`") {
      const span = codeSpanEnd(src, i);
      if (!span) {
        let run = 0;
        while (src[i + run] === "`") run++;
        text += src.slice(i, i + run);
        i += run;
        continue;
      }
      let value = src.slice(i + span.ticks, span.end - span.ticks).replace(/\n/g, " ");
      if (value.length > 2 && value.startsWith(" ") && value.endsWith(" ") && value.trim()) value = value.slice(1, -1);
      push({ type: "code", value });
      i = span.end;
      continue;
    }
    if (c === "[" || (c === "!" && src[i + 1] === "[")) {
      const open = c === "!" ? i + 1 : i;
      const close = closingBracket(src, open);
      if (close > 0 && src[close + 1] === "(") {
        const dest = linkDestination(src, close + 1);
        if (dest) {
          push({ type: "link", href: dest.href, children: parseInline(src.slice(open + 1, close)) });
          i = dest.end;
          continue;
        }
      }
      text += c;
      i++;
      continue;
    }
    if (c === "<") {
      const auto = /^<((?:https?:\/\/|mailto:)[^\s<>]+)>/i.exec(src.slice(i));
      if (auto) {
        push({ type: "link", href: auto[1], children: [{ type: "text", value: auto[1] }] });
        i += auto[0].length;
        continue;
      }
      text += c;
      i++;
      continue;
    }
    if (c === "*" || c === "_" || c === "~") {
      const double = src[i + 1] === c;
      if (c === "~" && !double) {
        text += c;
        i++;
        continue;
      }
      const delim = double ? c + c : c;
      const after = src[i + delim.length] ?? "";
      const before = src[i - 1] ?? "";
      const leftOk = after !== "" && /\S/.test(after) && !(c === "_" && /[\p{L}\p{N}]/u.test(before));
      if (leftOk) {
        const close = findCloser(src, i + delim.length, delim);
        if (close > 0) {
          const children = parseInline(src.slice(i + delim.length, close));
          const type = c === "~" ? "del" : double ? "strong" : "em";
          push({ type, children });
          i = close + delim.length;
          continue;
        }
      }
      text += delim;
      i += delim.length;
      continue;
    }
    text += c;
    i++;
  }
  flush();
  return out;
}

// ----------------------------------------------------------------- blocks

const FENCE = /^( {0,3})(`{3,}|~{3,})[ \t]*([^\s`]*)[^`]*$/;
const HEADING = /^ {0,3}(#{1,6})(?:[ \t]+(.*?))?(?:[ \t]+#+)?[ \t]*$/;
const RULE = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/;
const QUOTE = /^ {0,3}>/;
const LIST = /^( {0,3})([-*+]|(\d{1,9})([.)]))(?:([ \t]+)(.*))?$/;
const DELIMITER_CELL = /^:?-+:?$/;

const blank = (line: string) => line.trim() === "";
const indentOf = (line: string) => line.length - line.trimStart().length;

/** Cells of a table row; a `|` escaped as `\|` or inside a code span stays in the cell. */
export function splitRow(line: string): string[] {
  let s = line.trim();
  if (s.startsWith("|")) s = s.slice(1);
  if (s.endsWith("|") && !s.endsWith("\\|")) s = s.slice(0, -1);
  const cells: string[] = [];
  let cell = "";
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (c === "\\" && s[i + 1] === "|") {
      cell += "|";
      i++;
    } else if (c === "`") {
      const span = codeSpanEnd(s, i);
      const end = span ? span.end : i + 1;
      cell += s.slice(i, end);
      i = end - 1;
    } else if (c === "|") {
      cells.push(cell.trim());
      cell = "";
    } else {
      cell += c;
    }
  }
  cells.push(cell.trim());
  return cells;
}

function delimiterRow(line: string | undefined): Align[] | null {
  if (line === undefined || !line.includes("-")) return null;
  const cells = splitRow(line);
  if (!cells.every((c) => DELIMITER_CELL.test(c))) return null;
  return cells.map((c) =>
    c.startsWith(":") && c.endsWith(":") ? "center" : c.endsWith(":") ? "right" : c.startsWith(":") ? "left" : null,
  );
}

function tableStart(lines: string[], i: number): Align[] | null {
  if (!lines[i].includes("|")) return null;
  const align = delimiterRow(lines[i + 1]);
  if (!align || align.length !== splitRow(lines[i]).length) return null;
  return align;
}

function startsBlock(lines: string[], i: number): boolean {
  const line = lines[i];
  return (
    FENCE.test(line) ||
    HEADING.test(line) ||
    RULE.test(line) ||
    QUOTE.test(line) ||
    LIST.test(line) ||
    tableStart(lines, i) !== null
  );
}

function calloutOf(children: Block[]): Callout | null {
  const first = children[0];
  if (first?.type !== "paragraph") return null;
  const head = first.children[0];
  let label = "";
  if (head?.type === "strong") label = plainText(head.children);
  else if (head?.type === "text") label = /^\[!(\w+)\]/.exec(head.value)?.[1] ?? "";
  label = label.replace(/:\s*$/, "").trim().toLowerCase();
  if (["note", "let op", "info", "important", "belangrijk", "opmerking"].includes(label)) return "note";
  if (["warning", "waarschuwing", "caution", "opgelet", "pas op", "danger", "gevaar"].includes(label)) return "warning";
  if (label === "tip") return "tip";
  return null;
}

type Marker = { indent: number; bullet: string; ordered: boolean; start: number; content: number; rest: string };

function marker(line: string): Marker | null {
  const m = LIST.exec(line);
  if (!m) return null;
  const indent = m[1].length;
  const token = m[2];
  const spacing = m[5]?.length ?? 0;
  const rest = m[6] ?? "";
  const width = !rest ? 1 : spacing > 4 ? 1 : spacing;
  return {
    indent,
    bullet: m[3] ? m[4] : token,
    ordered: Boolean(m[3]),
    start: m[3] ? Number(m[3]) : 1,
    content: indent + token.length + width,
    rest: spacing > 4 ? " ".repeat(spacing - 1) + rest : rest,
  };
}

function parseList(lines: string[], start: number, slugger: Slugger): { block: Block; next: number } {
  const first = marker(lines[start])!;
  const items: string[][] = [];
  let loose = false;
  let i = start;
  while (i < lines.length) {
    const m = marker(lines[i]);
    if (!m || m.ordered !== first.ordered || m.bullet !== first.bullet || m.indent > first.indent + 3) break;
    const body = [m.rest];
    const rest: string[] = [];
    let pendingBlank = false;
    i++;
    while (i < lines.length) {
      const line = lines[i];
      if (blank(line)) {
        pendingBlank = true;
        rest.push("");
        i++;
        continue;
      }
      const ind = indentOf(line);
      const nested = ind > m.indent && LIST.test(line.trimStart());
      if (ind >= m.content || nested) {
        if (pendingBlank) loose = true;
        pendingBlank = false;
        rest.push(line);
        i++;
        continue;
      }
      if (!pendingBlank && !startsBlock(lines, i)) {
        // Lazy continuation of the item's paragraph.
        rest.push(" ".repeat(m.content) + line.trimStart());
        i++;
        continue;
      }
      break;
    }
    while (rest.length && rest[rest.length - 1] === "") rest.pop();
    const indents = rest.filter((l) => !blank(l)).map(indentOf);
    const cut = Math.min(m.content, ...(indents.length ? indents : [m.content]));
    body.push(...rest.map((l) => l.slice(Math.min(cut, indentOf(l)))));
    items.push(body);
    if (pendingBlank && i < lines.length) {
      const nextMarker = marker(lines[i]);
      if (nextMarker && nextMarker.ordered === first.ordered && nextMarker.bullet === first.bullet) loose = true;
    }
  }
  const parsed = items.map((body) => parseBlocks(body, slugger));
  if (!loose) {
    for (const body of items) {
      const inner = body.slice(1);
      for (let k = 0; k < inner.length - 1; k++) {
        if (blank(inner[k]) && !blank(inner[k + 1]) && !LIST.test(inner[k + 1])) loose = true;
      }
    }
  }
  return {
    block: { type: "list", ordered: first.ordered, start: first.start, tight: !loose, items: parsed },
    next: i,
  };
}

export function parseBlocks(lines: string[], slugger: Slugger = new Slugger()): Block[] {
  const out: Block[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (blank(line)) {
      i++;
      continue;
    }

    const fence = FENCE.exec(line);
    if (fence) {
      const indent = fence[1].length;
      const run = fence[2];
      const closer = new RegExp(`^ {0,3}${run[0] === "`" ? "`" : "~"}{${run.length},}[ \\t]*$`);
      const body: string[] = [];
      i++;
      while (i < lines.length && !closer.test(lines[i])) {
        body.push(lines[i].slice(Math.min(indent, indentOf(lines[i]))));
        i++;
      }
      i++; // closing fence (or end of input)
      out.push({ type: "code", lang: fence[3].toLowerCase(), value: body.join("\n") });
      continue;
    }

    const heading = HEADING.exec(line);
    if (heading) {
      const children = parseInline(heading[2] ?? "");
      const text = plainText(children).trim();
      out.push({ type: "heading", level: heading[1].length, id: slugger.slug(text), text, children });
      i++;
      continue;
    }

    if (RULE.test(line)) {
      out.push({ type: "hr" });
      i++;
      continue;
    }

    if (QUOTE.test(line)) {
      const body: string[] = [];
      while (i < lines.length && !blank(lines[i])) {
        if (QUOTE.test(lines[i])) body.push(lines[i].replace(/^ {0,3}> ?/, ""));
        else if (startsBlock(lines, i)) break;
        else body.push(lines[i]);
        i++;
      }
      const children = parseBlocks(body, slugger);
      const callout = calloutOf(children);
      out.push({ type: "quote", callout, children });
      continue;
    }

    const align = tableStart(lines, i);
    if (align) {
      const head = splitRow(line).map(parseInline);
      const rows: Inline[][][] = [];
      i += 2;
      while (i < lines.length && !blank(lines[i]) && lines[i].includes("|")) {
        const cells = splitRow(lines[i]);
        rows.push(align.map((_, k) => parseInline(cells[k] ?? "")));
        i++;
      }
      out.push({ type: "table", align, head, rows });
      continue;
    }

    if (LIST.test(line)) {
      const { block, next } = parseList(lines, i, slugger);
      out.push(block);
      i = next;
      continue;
    }

    const para = [line.trim()];
    i++;
    while (i < lines.length && !blank(lines[i]) && !startsBlock(lines, i)) {
      para.push(lines[i].trimStart());
      i++;
    }
    out.push({ type: "paragraph", children: parseInline(para.join("\n").replace(/[ \t]+$/, "")) });
  }
  return out;
}

/** Parses a Markdown body (without frontmatter). */
export function parseMarkdown(body: string): Block[] {
  const lines = body
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map((l) => l.replace(/^\t+/, (tabs) => "    ".repeat(tabs.length)));
  return parseBlocks(lines);
}

/** Every heading in document order, including those nested in quotes and lists. */
export function headingsOf(blocks: Block[]): Heading[] {
  const out: Heading[] = [];
  const walk = (list: Block[]) => {
    for (const b of list) {
      if (b.type === "heading") out.push({ level: b.level, id: b.id, text: b.text });
      else if (b.type === "quote") walk(b.children);
      else if (b.type === "list") b.items.forEach(walk);
    }
  };
  walk(blocks);
  return out;
}

/** Every link target in document order. */
export function linksOf(blocks: Block[]): string[] {
  const out: string[] = [];
  const inline = (nodes: Inline[]) => {
    for (const n of nodes) {
      if (n.type === "link") out.push(n.href);
      if (n.type === "strong" || n.type === "em" || n.type === "del" || n.type === "link") inline(n.children);
    }
  };
  const walk = (list: Block[]) => {
    for (const b of list) {
      if (b.type === "heading" || b.type === "paragraph") inline(b.children);
      else if (b.type === "quote") walk(b.children);
      else if (b.type === "list") b.items.forEach(walk);
      else if (b.type === "table") [...b.head, ...b.rows.flat()].forEach(inline);
    }
  };
  walk(blocks);
  return out;
}

/** A link target that is safe to render, or null (e.g. `javascript:`, protocol-relative). */
export function safeHref(href: string): string | null {
  const h = href.trim();
  if (/^(https?:|mailto:)/i.test(h)) return h;
  if (/^[/#?]/.test(h) && !h.startsWith("//") && !h.startsWith("/\\")) return h;
  return null;
}
