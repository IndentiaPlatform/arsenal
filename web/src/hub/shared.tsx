import type { ReactNode } from "react";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Badge } from "@indentia/ui/primitives/badge";

export const fmtBytes = (n: number | null | undefined) => {
  if (n === null || n === undefined || !Number.isFinite(n)) return "—";
  if (n < 1024) return `${n} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v >= 100 ? 0 : v >= 10 ? 1 : 2)} ${units[i]}`;
};

export const fmtNumber = (n: number | null | undefined) =>
  n === null || n === undefined ? "—" : new Intl.NumberFormat().format(n);

export const fmtDate = (iso?: string | null) => {
  if (!iso) return "—";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString();
};

export const fmtShortDate = (iso?: string | null) => {
  if (!iso) return "—";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toISOString().slice(0, 10);
};

export const humanParams = (n: number | null | undefined) => {
  if (!n) return "—";
  if (n >= 1e12) return `${(n / 1e12).toFixed(2)}T`;
  if (n >= 1e9) return `${(n / 1e9).toFixed(2)}B`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(1)}M`;
  if (n >= 1e3) return `${(n / 1e3).toFixed(1)}K`;
  return String(n);
};

export function GatedBadge({ gated }: { gated?: unknown }) {
  if (!gated) return null;
  const mode = typeof gated === "object" && gated !== null ? (gated as { mode?: string }).mode : undefined;
  return (
    <Badge variant="warning" title="Gated repository">
      {mode === "automatic" ? "Gated · auto" : "Gated"}
    </Badge>
  );
}

export function VisibilityBadge({ visibility }: { visibility?: string }) {
  if (!visibility) return null;
  if (visibility === "public") return <Badge variant="success">Public</Badge>;
  if (visibility === "internal") return <Badge variant="secondary">Internal</Badge>;
  return <Badge variant="outline">Private</Badge>;
}

export function MetadataRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-start justify-between gap-4 border-b py-2 last:border-b-0 text-sm">
      <span className="text-muted-foreground shrink-0">{label}</span>
      <span className="text-right break-words min-w-0">{children}</span>
    </div>
  );
}

export function Panel({
  title,
  description,
  actions,
  children,
  className = "",
}: {
  title: ReactNode;
  description?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <Card className={className}>
      <CardHeader className="flex flex-row items-start justify-between gap-3">
        <div className="min-w-0">
          <CardTitle className="text-base">{title}</CardTitle>
          {description ? <CardDescription>{description}</CardDescription> : null}
        </div>
        {actions ? <div className="flex items-center gap-2 shrink-0">{actions}</div> : null}
      </CardHeader>
      <CardContent>{children}</CardContent>
    </Card>
  );
}

/** Small, dependency-free Markdown renderer for model/dataset cards. */
export function MarkdownLite({ source }: { source?: string | null }) {
  if (!source || !source.trim()) return <p className="text-sm text-muted-foreground">No README yet.</p>;
  const lines = source.replace(/\r\n/g, "\n").split("\n");
  const out: ReactNode[] = [];
  let inCode = false;
  let code: string[] = [];
  let list: string[] = [];
  let key = 0;
  const flushList = () => {
    if (!list.length) return;
    out.push(
      <ul key={`ul-${key++}`} className="list-disc pl-5 my-2 space-y-1 text-sm">
        {list.map((item, i) => (
          <li key={i}>{renderInline(item)}</li>
        ))}
      </ul>,
    );
    list = [];
  };
  for (const line of lines) {
    if (line.trim().startsWith("```")) {
      if (inCode) {
        out.push(
          <pre key={`code-${key++}`} className="rounded-md bg-muted p-3 overflow-x-auto text-xs my-2">
            <code>{code.join("\n")}</code>
          </pre>,
        );
        code = [];
        inCode = false;
      } else {
        flushList();
        inCode = true;
      }
      continue;
    }
    if (inCode) {
      code.push(line);
      continue;
    }
    if (/^#{1,6}\s/.test(line)) {
      flushList();
      const m = /^(#{1,6})\s+(.*)$/.exec(line)!;
      const level = m[1].length;
      const text = renderInline(m[2]);
      const cls =
        level === 1 ? "text-2xl font-semibold mt-4 mb-2" : level === 2 ? "text-xl font-semibold mt-4 mb-2" : "text-base font-semibold mt-3 mb-1";
      out.push(
        <div key={`h-${key++}`} className={cls}>
          {text}
        </div>,
      );
      continue;
    }
    if (/^\s*[-*]\s+/.test(line)) {
      list.push(line.replace(/^\s*[-*]\s+/, ""));
      continue;
    }
    flushList();
    if (!line.trim()) {
      out.push(<div key={`sp-${key++}`} className="h-2" />);
    } else {
      out.push(
        <p key={`p-${key++}`} className="text-sm leading-6 my-1 break-words">
          {renderInline(line)}
        </p>,
      );
    }
  }
  flushList();
  if (inCode) {
    out.push(
      <pre key={`code-${key++}`} className="rounded-md bg-muted p-3 overflow-x-auto text-xs my-2">
        <code>{code.join("\n")}</code>
      </pre>,
    );
  }
  return <div className="min-w-0">{out}</div>;
}

function renderInline(text: string): ReactNode {
  const parts: ReactNode[] = [];
  const re = /`([^`]+)`|\*\*([^*]+)\*\*|\[([^\]]+)\]\(([^)\s]+)\)/g;
  let last = 0;
  let m: RegExpExecArray | null;
  let i = 0;
  while ((m = re.exec(text))) {
    if (m.index > last) parts.push(text.slice(last, m.index));
    if (m[1]) {
      parts.push(
        <code key={i++} className="rounded bg-muted px-1 py-0.5 text-xs font-mono">
          {m[1]}
        </code>,
      );
    } else if (m[2]) {
      parts.push(<strong key={i++}>{m[2]}</strong>);
    } else if (m[3] && m[4]) {
      const href = m[4];
      const safe = /^https?:\/\//.test(href) || href.startsWith("/");
      parts.push(
        safe ? (
          <a key={i++} href={href} className="text-primary underline underline-offset-2" target="_blank" rel="noreferrer">
            {m[3]}
          </a>
        ) : (
          m[3]
        ),
      );
    }
    last = m.index + m[0].length;
  }
  if (last < text.length) parts.push(text.slice(last));
  return parts;
}
