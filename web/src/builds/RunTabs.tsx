/**
 * Tab panels of a build run (task 7.2): published modules (drill into a
 * module's artifacts and dependencies), environment, VCS, issues, the raw
 * build-info JSON, the diff against another run and the release history.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { ArrowLeft, Download, ExternalLink } from "lucide-react";
import { useState, type ReactNode } from "react";
import { Link, useSearchParams } from "react-router";
import { CodeBlock } from "@indentia/ui/ops/agentic";
import { ActivityFeed, DataTable } from "@indentia/ui/ops/data";
import { SearchField } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import type { BuildFile, BuildInfo } from "../api/types";
import { withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { None } from "./BuildsPage";
import { lastSegment } from "./model";
import { buildDiff, buildFiles, buildRuns } from "./queries";
import {
  DIFF_KINDS,
  diffCounts,
  diffRows,
  fileLocation,
  issueRows,
  matchesVariable,
  moduleRows,
  releaseHistory,
  storedFiles,
  variables,
  vcsEntries,
  webLink,
  type DiffRow,
  type ModuleRow,
  type Variable,
} from "./runModel";

type RunProps = { name: string; number: string; info: BuildInfo; project?: string };

/** An empty tab: a title and a hint. */
export function Nothing({ title, hint }: { title: string; hint?: string }) {
  return (
    <Empty className="border">
      <EmptyHeader>
        <EmptyTitle>{title}</EmptyTitle>
        {hint ? <EmptyDescription>{hint}</EmptyDescription> : null}
      </EmptyHeader>
    </Empty>
  );
}

function NewTab({ href, label, children }: { href: string; label: string; children: ReactNode }) {
  return (
    <a href={href} target="_blank" rel="noreferrer noopener" aria-label={label} className="inline-flex items-center gap-1 text-primary underline-offset-4 hover:underline">
      <ExternalLink aria-hidden="true" className="size-3.5" />
      {children}
    </a>
  );
}

const Mono = ({ value }: { value?: string }) => (value ? <code className="break-all font-mono text-xs">{value}</code> : <None />);

/** Sets one search parameter (empty removes it), keeping the others. */
function useParam(key: string): [string, (v: string) => void] {
  const [params, setParams] = useSearchParams();
  return [
    params.get(key) ?? "",
    (v) =>
      setParams(
        (prev) => {
          const p = new URLSearchParams(prev);
          if (v) p.set(key, v);
          else p.delete(key);
          return p;
        },
        { replace: true },
      ),
  ];
}

export function ModulesTab({ name, number, info, project }: RunProps) {
  const { t } = useI18n();
  const modules = moduleRows(info);
  const [moduleId, setModule] = useParam("module");
  const current = modules.find((m) => m.id === moduleId);
  if (modules.length === 0) return <Nothing title={t("builds.run.modules.empty")} hint={t("builds.run.modules.empty.hint")} />;
  if (current) return <ModuleDetail name={name} number={number} module={current} project={project} onBack={() => setModule("")} />;
  const columns: ColumnDef<ModuleRow, unknown>[] = [
    {
      id: "id",
      accessorKey: "id",
      header: t("builds.run.col.module"),
      cell: ({ row }) => (
        <Button type="button" variant="link" className="h-auto p-0 font-medium" onClick={() => setModule(row.original.id)} aria-label={t("builds.run.module.open", { id: row.original.id })}>
          {row.original.id}
        </Button>
      ),
    },
    { id: "type", accessorFn: (m) => m.type ?? "", header: t("builds.run.col.type"), cell: ({ row }) => row.original.type || <None /> },
    { id: "artifacts", accessorFn: (m) => m.artifacts.length, header: t("builds.run.col.artifacts"), cell: ({ getValue }) => <span className="tabular-nums">{getValue() as number}</span> },
    {
      id: "dependencies",
      accessorFn: (m) => m.dependencies.length,
      header: t("builds.run.col.dependencies"),
      cell: ({ getValue }) => <span className="tabular-nums">{getValue() as number}</span>,
    },
  ];
  return <DataTable columns={columns} data={modules} getRowId={(m) => m.id} maxHeight="60vh" emptyLabel={t("builds.run.modules.empty")} />;
}

function ModuleDetail({ name, number, module, project, onBack }: { name: string; number: string; module: ModuleRow; project?: string; onBack: () => void }) {
  const { t } = useI18n();
  // Only asked when a file lacks its own repository and path.
  const needsSearch = module.artifacts.some((a) => !(a.originalDeploymentRepo && a.path));
  const files = useQuery({ ...buildFiles(name, number), enabled: needsSearch });
  const stored = storedFiles(files.data ?? []);
  const fileCell = (f: BuildFile) => {
    const at = fileLocation(f, stored);
    const label = f.name ?? f.id ?? "—";
    return at ? (
      <Link className="font-medium underline-offset-4 hover:underline" to={withScope(`/artifacts/${encodeURIComponent(at.repo)}/${at.path.split("/").map(encodeURIComponent).join("/")}`, project)}>
        {label}
      </Link>
    ) : (
      <span className="font-medium">{label}</span>
    );
  };
  const checksums = (f: BuildFile) => (
    <dl className="grid grid-cols-[auto_1fr] gap-x-2 text-xs">
      {(["sha256", "sha1", "md5"] as const).map((k) =>
        f[k] ? (
          <div key={k} className="contents">
            <dt className="text-muted-foreground uppercase">{k}</dt>
            <dd>
              <Mono value={f[k]} />
            </dd>
          </div>
        ) : null,
      )}
    </dl>
  );
  const artifactColumns: ColumnDef<BuildFile, unknown>[] = [
    { id: "name", accessorFn: (f) => f.name ?? "", header: t("builds.run.col.name"), cell: ({ row }) => fileCell(row.original) },
    { id: "type", accessorFn: (f) => f.type ?? "", header: t("builds.run.col.type"), cell: ({ row }) => row.original.type || <None /> },
    { id: "checksums", enableSorting: false, header: t("builds.run.col.checksums"), cell: ({ row }) => checksums(row.original) },
  ];
  const dependencyColumns: ColumnDef<BuildFile, unknown>[] = [
    { id: "id", accessorFn: (f) => f.id ?? f.name ?? "", header: t("builds.run.col.dependency"), cell: ({ row }) => <span className="font-medium">{row.original.id ?? row.original.name ?? "—"}</span> },
    { id: "type", accessorFn: (f) => f.type ?? "", header: t("builds.run.col.type"), cell: ({ row }) => row.original.type || <None /> },
    {
      id: "scopes",
      enableSorting: false,
      header: t("builds.run.col.scopes"),
      cell: ({ row }) =>
        row.original.scopes?.length ? (
          <span className="flex flex-wrap gap-1">
            {row.original.scopes.map((s) => (
              <Badge key={s} variant="outline">
                {s}
              </Badge>
            ))}
          </span>
        ) : (
          <None />
        ),
    },
    { id: "checksums", enableSorting: false, header: t("builds.run.col.checksums"), cell: ({ row }) => checksums(row.original) },
  ];
  return (
    <section aria-label={t("builds.run.module.title", { id: module.id })} className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center gap-2">
        <Button type="button" variant="ghost" size="sm" onClick={onBack}>
          <ArrowLeft aria-hidden="true" />
          {t("builds.run.module.back")}
        </Button>
        <h2 className="text-base font-semibold">{t("builds.run.module.title", { id: module.id })}</h2>
      </div>
      <h3 className="text-sm font-semibold">{t("builds.run.artifacts", { count: module.artifacts.length })}</h3>
      {files.isError ? <p className="text-xs text-muted-foreground">{t("builds.run.files.error")}</p> : null}
      {module.artifacts.length ? (
        <DataTable columns={artifactColumns} data={module.artifacts} getRowId={(f, i) => `${f.name ?? ""}:${i}`} maxHeight="40vh" emptyLabel={t("builds.run.artifacts.empty")} />
      ) : (
        <Nothing title={t("builds.run.artifacts.empty")} />
      )}
      <h3 className="text-sm font-semibold">{t("builds.run.dependencies", { count: module.dependencies.length })}</h3>
      {module.dependencies.length ? (
        <DataTable columns={dependencyColumns} data={module.dependencies} getRowId={(f, i) => `${f.id ?? ""}:${i}`} maxHeight="40vh" emptyLabel={t("builds.run.dependencies.empty")} />
      ) : (
        <Nothing title={t("builds.run.dependencies.empty")} />
      )}
    </section>
  );
}

export function EnvironmentTab({ info }: { info: BuildInfo }) {
  const { t } = useI18n();
  const [q, setQ] = useState("");
  const { env, system } = variables(info);
  if (env.length + system.length === 0) return <Nothing title={t("builds.run.env.empty")} hint={t("builds.run.env.empty.hint")} />;
  const columns: ColumnDef<Variable, unknown>[] = [
    { id: "key", accessorKey: "key", header: t("builds.run.col.variable"), cell: ({ row }) => <span className="font-mono text-xs">{row.original.key}</span> },
    { id: "value", accessorKey: "value", header: t("builds.run.col.value"), cell: ({ row }) => <span className="break-all font-mono text-xs">{row.original.value}</span> },
  ];
  const table = (title: string, list: Variable[]) => {
    const shown = list.filter((v) => matchesVariable(v, q));
    return (
      <section aria-label={title} className="flex flex-col gap-2">
        <h2 className="text-sm font-semibold">
          {title} <span className="font-normal text-muted-foreground">({shown.length})</span>
        </h2>
        {shown.length ? (
          <DataTable columns={columns} data={shown} getRowId={(v) => v.key} maxHeight="40vh" emptyLabel={t("builds.run.env.none")} />
        ) : (
          <p className="text-sm text-muted-foreground">{list.length ? t("builds.run.env.noMatch") : t("builds.run.env.none")}</p>
        )}
      </section>
    );
  };
  return (
    <div className="flex flex-col gap-4">
      <SearchField id="build-env-q" label={t("builds.run.env.search")} value={q} onChange={(e) => setQ(e.target.value)} className="max-w-md" />
      {table(t("builds.run.env.environment"), env)}
      {table(t("builds.run.env.system"), system)}
    </div>
  );
}

export function VcsTab({ info }: { info: BuildInfo }) {
  const { t } = useI18n();
  const list = vcsEntries(info);
  if (list.length === 0) return <Nothing title={t("builds.run.vcs.empty")} hint={t("builds.run.vcs.empty.hint")} />;
  type Row = (typeof list)[number];
  const columns: ColumnDef<Row, unknown>[] = [
    { id: "revision", accessorFn: (v) => v.revision ?? "", header: t("builds.run.col.revision"), cell: ({ row }) => <Mono value={row.original.revision} /> },
    { id: "branch", accessorFn: (v) => v.branch ?? "", header: t("builds.run.col.branch"), cell: ({ row }) => row.original.branch || <None /> },
    {
      id: "url",
      accessorFn: (v) => v.url ?? "",
      header: t("builds.run.col.url"),
      cell: ({ row }) => {
        const href = webLink(row.original.url);
        if (href) return <NewTab href={href} label={t("builds.run.newTab", { what: href })}>{href}</NewTab>;
        return row.original.url ? <span className="break-all">{row.original.url}</span> : <None />;
      },
    },
    { id: "message", accessorFn: (v) => v.message ?? "", header: t("builds.run.col.message"), cell: ({ row }) => row.original.message || <None /> },
  ];
  return <DataTable columns={columns} data={list} getRowId={(_, i) => String(i)} emptyLabel={t("builds.run.vcs.empty")} />;
}

export function IssuesTab({ info }: { info: BuildInfo }) {
  const { t } = useI18n();
  const list = issueRows(info);
  const tracker = info.issues?.tracker?.name ? [info.issues.tracker.name, info.issues.tracker.version].filter(Boolean).join(" ") : undefined;
  if (list.length === 0) return <Nothing title={t("builds.run.issues.empty")} hint={t("builds.run.issues.empty.hint")} />;
  type Row = (typeof list)[number];
  const columns: ColumnDef<Row, unknown>[] = [
    {
      id: "key",
      accessorFn: (i) => i.key ?? "",
      header: t("builds.run.col.issue"),
      cell: ({ row }) => {
        const href = webLink(row.original.url);
        return href ? (
          <NewTab href={href} label={t("builds.run.newTab", { what: row.original.key ?? href })}>
            {row.original.key}
          </NewTab>
        ) : (
          <span className="font-medium">{row.original.key}</span>
        );
      },
    },
    { id: "summary", accessorFn: (i) => i.summary ?? "", header: t("builds.run.col.summary"), cell: ({ row }) => row.original.summary || <None /> },
    {
      id: "aggregated",
      accessorFn: (i) => (i.aggregated ? 1 : 0),
      header: t("builds.run.col.origin"),
      cell: ({ row }) => <Badge variant={row.original.aggregated ? "outline" : "secondary"}>{row.original.aggregated ? t("builds.run.issue.earlier") : t("builds.run.issue.this")}</Badge>,
    },
  ];
  return (
    <div className="flex flex-col gap-2">
      {tracker ? <p className="text-sm text-muted-foreground">{t("builds.run.issues.tracker", { tracker })}</p> : null}
      <DataTable columns={columns} data={list} getRowId={(i, n) => `${i.key}:${n}`} emptyLabel={t("builds.run.issues.empty")} />
    </div>
  );
}

/** Saves a text as a file through a temporary object URL. */
export function saveFile(data: Blob, fileName: string) {
  const url = URL.createObjectURL(data);
  const a = document.createElement("a");
  a.href = url;
  a.download = fileName;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 0);
}

export function JsonTab({ name, number, info }: RunProps) {
  const { t } = useI18n();
  const text = JSON.stringify(info, null, 2);
  return (
    <div className="flex flex-col gap-2">
      <div className="flex justify-end">
        <Button type="button" variant="outline" size="sm" onClick={() => saveFile(new Blob([text], { type: "application/json" }), `${name}-${number}.json`)}>
          <Download aria-hidden="true" />
          {t("builds.run.json.download")}
        </Button>
      </div>
      <CodeBlock code={text} language="JSON" className="max-h-[60vh] overflow-auto" />
    </div>
  );
}

const CHANGE_VARIANT = { new: "default", updated: "secondary", removed: "destructive" } as const;

export function DiffTab({ name, number, project }: Omit<RunProps, "info">) {
  const { t } = useI18n();
  const runs = useQuery(buildRuns(name, project));
  const others = (runs.data ?? []).map((r) => lastSegment(r.uri)).filter((n) => n && n !== number);
  const [other, setOther] = useParam("diff");
  const diff = useQuery({ ...buildDiff(name, number, other, project), enabled: !!other });
  let body: ReactNode;
  if (runs.isPending) body = <Loading />;
  else if (runs.isError) body = <ErrorState error={runs.error} onRetry={() => void runs.refetch()} />;
  else if (others.length === 0) body = <Nothing title={t("builds.run.diff.alone")} hint={t("builds.run.diff.alone.hint")} />;
  else if (!other) body = <p className="text-sm text-muted-foreground">{t("builds.run.diff.pick")}</p>;
  else if (diff.isPending) body = <Loading />;
  else if (diff.isError) body = <ErrorState error={diff.error} onRetry={() => void diff.refetch()} />;
  else {
    const columns: ColumnDef<DiffRow, unknown>[] = [
      {
        id: "change",
        accessorKey: "change",
        header: t("builds.run.col.change"),
        cell: ({ row }) => <Badge variant={CHANGE_VARIANT[row.original.change]}>{t(`builds.run.diff.${row.original.change}` as MessageKey)}</Badge>,
      },
      { id: "label", accessorKey: "label", header: t("builds.run.col.name"), cell: ({ row }) => <span className="font-medium break-all">{row.original.label}</span> },
      { id: "before", enableSorting: false, header: t("builds.run.col.before", { number: other }), cell: ({ row }) => <Mono value={row.original.before} /> },
      { id: "after", enableSorting: false, header: t("builds.run.col.after", { number }), cell: ({ row }) => <Mono value={row.original.after} /> },
    ];
    const sections = DIFF_KINDS.map((kind) => {
      const rows = diffRows(diff.data, kind);
      const c = diffCounts(diff.data, kind);
      const title = t(`builds.run.diff.${kind}` as MessageKey);
      return (
        <section key={kind} aria-label={title} className="flex flex-col gap-2">
          <h2 className="text-sm font-semibold">
            {title}{" "}
            <span className="font-normal text-muted-foreground">{t("builds.run.diff.counts", { new: c.new, updated: c.updated, removed: c.removed })}</span>
          </h2>
          {rows.length ? (
            <DataTable columns={columns} data={rows} getRowId={(r) => r.id} maxHeight="40vh" emptyLabel={t("builds.run.diff.same")} />
          ) : (
            <p className="text-sm text-muted-foreground">{t("builds.run.diff.same")}</p>
          )}
        </section>
      );
    });
    body = <div className="flex flex-col gap-4">{sections}</div>;
  }
  return (
    <div className="flex flex-col gap-4">
      {others.length ? (
        <Field className="max-w-xs">
          <FieldLabel htmlFor="build-diff-other">{t("builds.run.diff.against")}</FieldLabel>
          <NativeSelect id="build-diff-other" value={other} onChange={(e) => setOther(e.target.value)}>
            <NativeSelectOption value="">{t("builds.run.diff.choose")}</NativeSelectOption>
            {others.map((n) => (
              <NativeSelectOption key={n} value={n}>
                #{n}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </Field>
      ) : null}
      {body}
    </div>
  );
}

export function HistoryTab({ info }: { info: BuildInfo }) {
  const { t, locale } = useI18n();
  const list = releaseHistory(info);
  if (list.length === 0) return <Nothing title={t("builds.run.history.empty")} hint={t("builds.run.history.empty.hint")} />;
  return (
    <ActivityFeed
      title={t("builds.run.history.title")}
      className="max-w-2xl rounded-md border p-2"
      items={list.map((s, i) => ({
        id: String(i),
        label: s.repository ? t("builds.run.history.label", { status: s.status ?? "", repo: s.repository }) : (s.status ?? ""),
        sublabel: [s.user ? t("builds.run.history.by", { user: s.user }) : undefined, s.comment].filter(Boolean).join(" · ") || t("builds.run.history.noComment"),
        status: "done" as const,
        time: s.timestamp ? formatDate(s.timestamp, locale) : undefined,
      }))}
    />
  );
}
