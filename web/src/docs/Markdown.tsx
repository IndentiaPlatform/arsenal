import { useEffect, useRef, useState, type ReactNode } from "react";
import { Link } from "react-router";
import { Check, Copy, Info, Lightbulb, Link2, TriangleAlert } from "lucide-react";
import { useI18n } from "../i18n/i18n";
import { safeHref, type Block, type Callout, type Inline } from "./parser";

function InlineNodes({ nodes }: { nodes: Inline[] }) {
  return (
    <>
      {nodes.map((n, i) => (
        <InlineNode key={i} node={n} />
      ))}
    </>
  );
}

function DocLink({ href, children }: { href: string; children: ReactNode }) {
  const safe = safeHref(href);
  if (safe === null) return <span className="docs-badlink">{children}</span>;
  if (safe.startsWith("#")) return <a href={safe}>{children}</a>;
  if (safe.startsWith("/") || safe.startsWith("?")) return <Link to={safe}>{children}</Link>;
  if (/^mailto:/i.test(safe)) return <a href={safe}>{children}</a>;
  return (
    <a href={safe} target="_blank" rel="noreferrer noopener">
      {children}
    </a>
  );
}

function InlineNode({ node }: { node: Inline }) {
  switch (node.type) {
    case "text":
      return <>{node.value}</>;
    case "code":
      return <code>{node.value}</code>;
    case "strong":
      return (
        <strong>
          <InlineNodes nodes={node.children} />
        </strong>
      );
    case "em":
      return (
        <em>
          <InlineNodes nodes={node.children} />
        </em>
      );
    case "del":
      return (
        <del>
          <InlineNodes nodes={node.children} />
        </del>
      );
    case "link":
      return (
        <DocLink href={node.href}>
          <InlineNodes nodes={node.children} />
        </DocLink>
      );
    case "break":
      return <br />;
  }
}

export function CodeBlock({ lang, value }: { lang: string; value: string }) {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setCopied(false), 1600);
    } catch {
      /* Clipboard unavailable (insecure origin or denied): leave the text selectable. */
    }
  };
  return (
    <div className="docs-code">
      <div className="docs-code-bar">
        <span>{lang || "text"}</span>
        <button type="button" onClick={copy} aria-label={t("docs.copyCode")} title={t("docs.copyCode")}>
          {copied ? <Check /> : <Copy />}
          <span aria-live="polite">{copied ? t("docs.copied") : t("docs.copy")}</span>
        </button>
      </div>
      <pre tabIndex={0}>
        <code data-lang={lang || undefined}>{value}</code>
      </pre>
    </div>
  );
}

const calloutIcons: Record<Callout, typeof Info> = { note: Info, warning: TriangleAlert, tip: Lightbulb };

function Heading({ level, id, children }: { level: number; id: string; children: ReactNode }) {
  const { t } = useI18n();
  const Tag = `h${Math.min(Math.max(level, 1), 6)}` as "h1";
  return (
    <Tag id={id}>
      {children}
      {level > 1 && (
        <a className="docs-anchor" href={`#${id}`} aria-label={t("docs.anchor")} title={t("docs.anchor")}>
          <Link2 aria-hidden />
        </a>
      )}
    </Tag>
  );
}

function BlockNode({ block, tight }: { block: Block; tight?: boolean }) {
  const { t } = useI18n();
  switch (block.type) {
    case "heading":
      return (
        <Heading level={block.level} id={block.id}>
          <InlineNodes nodes={block.children} />
        </Heading>
      );
    case "paragraph":
      return tight ? (
        <InlineNodes nodes={block.children} />
      ) : (
        <p>
          <InlineNodes nodes={block.children} />
        </p>
      );
    case "code":
      return <CodeBlock lang={block.lang} value={block.value} />;
    case "hr":
      return <hr />;
    case "quote": {
      if (!block.callout) {
        return (
          <blockquote>
            <Blocks blocks={block.children} />
          </blockquote>
        );
      }
      const Icon = calloutIcons[block.callout];
      return (
        <aside className="docs-callout" data-kind={block.callout} aria-label={t(`docs.callout.${block.callout}`)}>
          <Icon aria-hidden />
          <div>
            <Blocks blocks={block.children} />
          </div>
        </aside>
      );
    }
    case "list": {
      const items = block.items.map((item, i) => (
        <li key={i}>
          {item.map((b, k) => (
            <BlockNode key={k} block={b} tight={block.tight} />
          ))}
        </li>
      ));
      return block.ordered ? <ol start={block.start !== 1 ? block.start : undefined}>{items}</ol> : <ul>{items}</ul>;
    }
    case "table":
      return (
        <div className="docs-table" tabIndex={0}>
          <table>
            <thead>
              <tr>
                {block.head.map((cell, k) => (
                  <th key={k} style={block.align[k] ? { textAlign: block.align[k]! } : undefined}>
                    <InlineNodes nodes={cell} />
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {block.rows.map((row, r) => (
                <tr key={r}>
                  {row.map((cell, k) => (
                    <td key={k} style={block.align[k] ? { textAlign: block.align[k]! } : undefined}>
                      <InlineNodes nodes={cell} />
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
  }
}

export function Blocks({ blocks }: { blocks: Block[] }) {
  return (
    <>
      {blocks.map((b, i) => (
        <BlockNode key={i} block={b} />
      ))}
    </>
  );
}

/** Renders parsed Markdown as React elements; no source text is ever injected as HTML. */
export function Markdown({ blocks }: { blocks: Block[] }) {
  return (
    <div className="docs-prose">
      <Blocks blocks={blocks} />
    </div>
  );
}
