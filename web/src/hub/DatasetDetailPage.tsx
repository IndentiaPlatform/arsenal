import { useQuery } from "@tanstack/react-query";
import {
  ArrowLeft,
  BarChart3,
  ChevronLeft,
  ChevronRight,
  Database,
  Download,
  FileCode2,
  Filter,
  MessageSquare,
  RefreshCw,
  Search,
  Settings2,
  Table2,
} from "lucide-react";
import { useMemo, useState, type FormEvent } from "react";
import { Link, useParams } from "react-router";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { queries } from "../api";
import { hub, type TreeEntry } from "../api/hub";
import { CopyButton } from "../components/CopyButton";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { AccessPanel, DiscussionsTab, LikeControl, RepoEditDialog } from "./community";
import { fmtBytes, fmtDate, fmtNumber, GatedBadge, MarkdownLite, MetadataRow, Panel, VisibilityBadge } from "./shared";

const PAGE_SIZE = 25;

function cellText(v: unknown): string {
  if (v === null || v === undefined) return "—";
  if (typeof v === "string") return v;
  if (typeof v === "number" || typeof v === "boolean") return String(v);
  try {
    return JSON.stringify(v);
  } catch {
    return String(v);
  }
}

function isText(path: string) {
  const lower = path.toLowerCase();
  return /\.(md|txt|json|jsonl|csv|tsv|ya?ml|toml|parquet)$/.test(lower) || !lower.includes(".");
}

function DatasetViewer({ ns, name, ready }: { ns: string; name: string; ready: boolean }) {
  const nl = useI18n().locale === "nl";
  const dataset = `${ns}/${name}`;
  const [config, setConfig] = useState("");
  const [split, setSplit] = useState("");
  const [offset, setOffset] = useState(0);
  const [mode, setMode] = useState<"browse" | "search" | "filter">("browse");
  const [termInput, setTermInput] = useState("");
  const [applied, setApplied] = useState("");
  const splitsQ = useQuery({
    queryKey: ["hub-dataset-splits", ns, name],
    queryFn: () => hub.datasets.splits(dataset),
    enabled: ready,
    retry: false,
  });
  const splits = useMemo(() => splitsQ.data?.splits ?? [], [splitsQ.data]);
  const configs = useMemo(() => [...new Set(splits.map((s) => s.config))], [splits]);
  const activeConfig = config || configs[0] || "default";
  const splitChoices = splits.filter((s) => s.config === activeConfig);
  const activeSplit = split || splitChoices[0]?.split || splits[0]?.split || "train";
  const rowsQ = useQuery({
    queryKey: ["hub-dataset-rows", ns, name, activeConfig, activeSplit, mode, applied, offset],
    queryFn: () => {
      if (mode === "search") return hub.datasets.search(dataset, activeConfig, activeSplit, applied, offset, PAGE_SIZE);
      if (mode === "filter") return hub.datasets.filter(dataset, activeConfig, activeSplit, applied, offset, PAGE_SIZE, "row_idx desc");
      return hub.datasets.rows(dataset, activeConfig, activeSplit, offset, PAGE_SIZE);
    },
    enabled: ready && splitsQ.isSuccess && splits.length > 0,
    retry: false,
  });
  const statsQ = useQuery({
    queryKey: ["hub-dataset-stats", ns, name, activeConfig, activeSplit],
    queryFn: () => hub.datasets.statistics(dataset, activeConfig, activeSplit),
    enabled: ready && splitsQ.isSuccess,
    retry: false,
  });
  const total = rowsQ.data?.num_rows_total ?? 0;
  const page = Math.floor(offset / PAGE_SIZE) + 1;
  const pages = Math.max(1, Math.ceil(total / PAGE_SIZE));
  const features = rowsQ.data?.features ?? [];
  function submit(e: FormEvent) {
    e.preventDefault();
    setApplied(termInput.trim());
    setOffset(0);
  }
  function changeMode(next: string) {
    setMode(next as typeof mode);
    setOffset(0);
  }
  if (splitsQ.isError) return <ErrorState error={splitsQ.error} onRetry={() => void splitsQ.refetch()} />;
  if (splitsQ.isPending && ready) return <Loading />;
  if (!splits.length) {
    return (
      <Panel title="Dataset Viewer">
        <p className="text-sm text-muted-foreground">
          {nl
            ? "Geen tabelbestanden (CSV, TSV, JSONL of JSON) gevonden in deze dataset."
            : "No tabular files (CSV, TSV, JSONL or JSON) found in this dataset."}
        </p>
      </Panel>
    );
  }
  return (
    <div className="flex flex-col gap-4">
      <Panel
        title={
          <span className="flex items-center gap-2">
            <Table2 size={17} /> Dataset Viewer
          </span>
        }
        description={
          nl
            ? "Bekijk rijen, zoek en filter zonder de dataset te downloaden."
            : "Browse rows, search and filter without downloading the dataset."
        }
        actions={
          <>
            <NativeSelect
              aria-label="Config"
              value={activeConfig}
              onChange={(e) => {
                setConfig(e.target.value);
                setSplit("");
                setOffset(0);
              }}
            >
              {configs.map((c) => (
                <NativeSelectOption key={c} value={c}>
                  {c}
                </NativeSelectOption>
              ))}
            </NativeSelect>
            <NativeSelect
              aria-label={nl ? "Split" : "Split"}
              value={activeSplit}
              onChange={(e) => {
                setSplit(e.target.value);
                setOffset(0);
              }}
            >
              {splitChoices.map((s) => (
                <NativeSelectOption key={s.split} value={s.split}>
                  {s.split} · {fmtNumber(s.num_rows)} {nl ? "rijen" : "rows"}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </>
        }
      >
        <form onSubmit={submit} className="mb-3 flex flex-wrap items-center gap-2">
          <NativeSelect aria-label={nl ? "Modus" : "Mode"} value={mode} onChange={(e) => changeMode(e.target.value)} className="w-32">
            <NativeSelectOption value="browse">{nl ? "Bladeren" : "Browse"}</NativeSelectOption>
            <NativeSelectOption value="search">{nl ? "Zoeken" : "Search"}</NativeSelectOption>
            <NativeSelectOption value="filter">{nl ? "Filter WHERE" : "Filter WHERE"}</NativeSelectOption>
          </NativeSelect>
          <div className="relative flex-1 min-w-56">
            {mode === "search" ? (
              <Search size={15} className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground" />
            ) : mode === "filter" ? (
              <Filter size={15} className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground" />
            ) : null}
            <Input
              aria-label={mode === "filter" ? (nl ? "WHERE-clausule" : "WHERE clause") : nl ? "Zoekterm" : "Search query"}
              className={mode === "browse" ? "" : "pl-9"}
              disabled={mode === "browse"}
              placeholder={
                mode === "filter"
                  ? "label = 'positive'  ·  label LIKE '%pos%'  ·  label != 'neg'"
                  : mode === "search"
                    ? nl
                      ? "Zoek in alle kolommen…"
                      : "Search across all columns…"
                    : nl
                      ? "Kies Zoeken of Filter om te filteren"
                      : "Choose Search or Filter to narrow rows"
              }
              value={termInput}
              onChange={(e) => setTermInput(e.target.value)}
            />
          </div>
          {mode !== "browse" ? (
            <Button type="submit" size="sm" variant="outline">
              {nl ? "Toepassen" : "Apply"}
            </Button>
          ) : null}
          <span className="ml-auto text-xs text-muted-foreground">
            {fmtNumber(total)} {nl ? "rijen" : "rows"}
          </span>
        </form>
        {rowsQ.isError ? (
          <ErrorState error={rowsQ.error} onRetry={() => void rowsQ.refetch()} />
        ) : rowsQ.isPending ? (
          <Loading />
        ) : features.length === 0 ? (
          <p className="text-sm text-muted-foreground">{nl ? "Geen rijen gevonden." : "No rows found."}</p>
        ) : (
          <>
            <div className="rounded-lg border overflow-auto max-h-[520px]">
              <Table>
                <TableHeader className="sticky top-0 bg-card z-10">
                  <TableRow>
                    <TableHead className="w-16 text-right">#</TableHead>
                    {features.map((f) => (
                      <TableHead key={f.name}>
                        <span className="font-mono text-xs">{f.name}</span>
                        <span className="ml-1 text-[10px] text-muted-foreground font-normal">{f.type.dtype.replace(/^Value\('|'\)$/g, "")}</span>
                      </TableHead>
                    ))}
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {(rowsQ.data?.rows ?? []).map((r) => (
                    <TableRow key={r.row_idx}>
                      <TableCell className="text-right text-xs text-muted-foreground">{r.row_idx}</TableCell>
                      {features.map((f) => {
                        const raw = r.row[f.name];
                        const text = cellText(raw);
                        return (
                          <TableCell key={f.name} className="text-xs max-w-[320px]">
                            <span className={raw === null || raw === undefined ? "text-muted-foreground" : "line-clamp-2 break-words"} title={text.length > 80 ? text : undefined}>
                              {text.length > 160 ? `${text.slice(0, 160)}…` : text}
                            </span>
                          </TableCell>
                        );
                      })}
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
            <div className="mt-3 flex items-center justify-between gap-2 text-sm">
              <span className="text-muted-foreground">
                {nl ? "Pagina" : "Page"} {page} / {pages}
              </span>
              <div className="flex items-center gap-2">
                <Button variant="outline" size="sm" disabled={offset === 0} onClick={() => setOffset(Math.max(0, offset - PAGE_SIZE))}>
                  <ChevronLeft size={15} /> {nl ? "Vorige" : "Previous"}
                </Button>
                <Button variant="outline" size="sm" disabled={offset + PAGE_SIZE >= total} onClick={() => setOffset(offset + PAGE_SIZE)}>
                  {nl ? "Volgende" : "Next"} <ChevronRight size={15} />
                </Button>
              </div>
            </div>
          </>
        )}
      </Panel>

      <Panel
        title={
          <span className="flex items-center gap-2">
            <BarChart3 size={17} /> {nl ? "Kolomstatistieken" : "Column statistics"}
          </span>
        }
        description={`${activeConfig}/${activeSplit}`}
      >
        {statsQ.isPending ? (
          <Loading />
        ) : statsQ.isError ? (
          <p className="text-sm text-muted-foreground">{nl ? "Statistieken zijn niet beschikbaar voor deze split." : "Statistics are not available for this split."}</p>
        ) : (
          <div className="rounded-lg border overflow-x-auto">
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{nl ? "Kolom" : "Column"}</TableHead>
                  <TableHead className="text-right">Unique</TableHead>
                  <TableHead className="text-right">Null</TableHead>
                  <TableHead className="text-right">Min</TableHead>
                  <TableHead className="text-right">Max</TableHead>
                  <TableHead className="text-right">Mean</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {(statsQ.data?.statistics ?? []).map((s) => (
                  <TableRow key={s.column_name}>
                    <TableCell className="font-mono text-xs">{s.column_name}</TableCell>
                    <TableCell className="text-right">{fmtNumber(s.column_statistics.num_unique)}</TableCell>
                    <TableCell className="text-right">{fmtNumber(s.column_statistics.null_count)}</TableCell>
                    <TableCell className="text-right">{s.column_statistics.min ?? "—"}</TableCell>
                    <TableCell className="text-right">{s.column_statistics.max ?? "—"}</TableCell>
                    <TableCell className="text-right">
                      {s.column_statistics.mean !== null ? Number(s.column_statistics.mean).toFixed(3) : "—"}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
        )}
      </Panel>
    </div>
  );
}

function DatasetFileInspector({ ns, name, entry, onClose }: { ns: string; name: string; entry: TreeEntry | null; onClose: () => void }) {
  const nl = useI18n().locale === "nl";
  const path = entry?.path ?? "";
  const previewable = !!entry && isText(path) && (entry.size ?? 0) <= 512 * 1024;
  const text = useQuery({
    queryKey: ["hub-dataset-file", ns, name, path],
    queryFn: () => hub.datasets.file(ns, name, "main", path),
    enabled: previewable,
    retry: false,
  });
  return (
    <Dialog open={!!entry} onOpenChange={(v) => !v && onClose()}>
      <DialogContent className="max-w-4xl max-h-[85vh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 break-all">
            <FileCode2 size={18} /> {path}
          </DialogTitle>
          <DialogDescription>{entry?.size !== undefined ? fmtBytes(entry.size) : ""}</DialogDescription>
        </DialogHeader>
        {previewable ? (
          text.isPending ? (
            <Loading />
          ) : text.isError ? (
            <p className="text-sm text-muted-foreground">{nl ? "Voorbeeld niet beschikbaar." : "Preview unavailable."}</p>
          ) : (
            <pre className="rounded-md bg-muted p-3 overflow-auto text-xs whitespace-pre-wrap break-words max-h-[50vh]">{text.data}</pre>
          )
        ) : (
          <p className="text-sm text-muted-foreground">
            {nl ? "Dit bestand wordt niet inline getoond." : "This file is not previewed inline."}
          </p>
        )}
        <a
          className="text-sm text-primary underline inline-flex items-center gap-1.5"
          href={`/datasets/${encodeURIComponent(ns)}/${encodeURIComponent(name)}/resolve/main/${path.split("/").map(encodeURIComponent).join("/")}`}
        >
          <Download size={14} /> {nl ? "Downloaden" : "Download"}
        </a>
      </DialogContent>
    </Dialog>
  );
}

export function DatasetDetailPage() {
  const { ns = "", name = "" } = useParams();
  const nl = useI18n().locale === "nl";
  const [tab, setTab] = useState("viewer");
  const [editOpen, setEditOpen] = useState(false);
  const [inspected, setInspected] = useState<TreeEntry | null>(null);
  const me = useQuery(queries.me());
  const repoQ = useQuery({ queryKey: ["hub-repo", "dataset", ns, name], queryFn: () => hub.repos.get("dataset", ns, name) });
  const infoQ = useQuery({ queryKey: ["hub-dataset-info", ns, name], queryFn: () => hub.datasets.info(ns, name), retry: false });
  const ready = infoQ.isSuccess;
  const treeQ = useQuery({
    queryKey: ["hub-dataset-tree", ns, name],
    queryFn: () => hub.datasets.tree(ns, name, "main", true),
    enabled: ready,
  });
  const files = useMemo(() => treeQ.data ?? [], [treeQ.data]);
  const readme = files.find((f) => f.type === "file" && f.path.toLowerCase() === "readme.md");
  const readmeQ = useQuery({
    queryKey: ["hub-dataset-readme", ns, name],
    queryFn: () => hub.datasets.file(ns, name, "main", readme!.path),
    enabled: !!readme && ready,
    retry: false,
  });
  const croissantQ = useQuery({
    queryKey: ["hub-dataset-croissant", ns, name],
    queryFn: () => hub.datasets.croissant(ns, name),
    enabled: ready && tab === "overview",
    retry: false,
  });
  const repo = repoQ.data;
  const isOwner = !!repo && (me.data?.is_admin === true || me.data?.username === repo.owner);
  const origin = typeof window !== "undefined" ? window.location.origin : "";
  const cloneUrl = `${origin}/datasets/${ns}/${name}.git`;
  const totalSize = files.reduce((sum, f) => sum + (f.size ?? 0), 0);
  if (repoQ.isError && infoQ.isError) {
    return (
      <section className="flex flex-col gap-4">
        <Button variant="ghost" size="sm" asChild>
          <Link to="/datasets">
            <ArrowLeft size={15} /> {nl ? "Datasets" : "Datasets"}
          </Link>
        </Button>
        <ErrorState error={repoQ.error} onRetry={() => void repoQ.refetch()} />
      </section>
    );
  }
  return (
    <section className="flex flex-col gap-5">
      <div className="flex items-center gap-2 text-sm text-muted-foreground">
        <Button variant="ghost" size="sm" asChild>
          <Link to="/datasets">
            <ArrowLeft size={15} /> {nl ? "Datasets" : "Datasets"}
          </Link>
        </Button>
        <span>/</span>
        <span className="font-mono">{ns}/{name}</span>
      </div>
      <div className="flex flex-col gap-4 md:flex-row md:items-start md:justify-between">
        <div className="flex items-start gap-4 min-w-0">
          <div className="hidden sm:flex h-14 w-14 shrink-0 items-center justify-center rounded-xl bg-gradient-to-br from-emerald-500/15 to-teal-500/10 text-emerald-600 dark:text-emerald-300">
            <Database size={28} />
          </div>
          <div className="min-w-0">
            <h1 className="text-2xl font-semibold tracking-tight break-all">{ns}/{name}</h1>
            <p className="mt-1 text-sm text-muted-foreground max-w-3xl">
              {repo?.description || (ready ? (nl ? "Geen omschrijving." : "No description.") : nl ? "Nog geen commit gepusht." : "No commit pushed yet.")}
            </p>
            <div className="mt-2 flex flex-wrap items-center gap-1.5">
              {repo ? <VisibilityBadge visibility={repo.visibility} /> : null}
              {repo?.gated || infoQ.data?.gated ? <GatedBadge gated={repo?.gated ?? true} /> : null}
              {repo?.license ?? infoQ.data?.cardData?.license ? <Badge variant="outline">{repo?.license ?? infoQ.data?.cardData?.license}</Badge> : null}
              {(repo?.tags ?? []).map((t) => (
                <Badge key={t} variant="ghost">
                  #{t}
                </Badge>
              ))}
            </div>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2 shrink-0">
          <LikeControl kind="dataset" ns={ns} name={name} />
          <Button variant="outline" size="sm" onClick={() => void Promise.all([repoQ.refetch(), infoQ.refetch(), treeQ.refetch()])}>
            <RefreshCw size={15} className={repoQ.isFetching || infoQ.isFetching ? "animate-spin" : ""} />
          </Button>
          {isOwner ? (
            <Button variant="outline" size="sm" onClick={() => setEditOpen(true)}>
              <Settings2 size={15} /> {nl ? "Instellingen" : "Settings"}
            </Button>
          ) : null}
        </div>
      </div>

      {repoQ.isPending && infoQ.isPending ? (
        <Loading />
      ) : !ready && !infoQ.isPending ? (
        <Alert>
          <AlertDescription>
            {nl
              ? "Deze dataset heeft nog geen snapshot. Push bestanden via de Hub API of Git LFS."
              : "This dataset has no snapshot yet. Push files with the Hub API or Git LFS."}
          </AlertDescription>
        </Alert>
      ) : (
        <>
          <div className="flex flex-wrap gap-3 text-sm">
            <span className="rounded-lg border bg-card px-3 py-1.5">
              <strong>{fmtNumber(infoQ.data?.siblings?.length ?? files.length)}</strong>{" "}
              <span className="text-muted-foreground">{nl ? "bestanden" : "files"}</span>
            </span>
            <span className="rounded-lg border bg-card px-3 py-1.5">
              <strong>{fmtBytes(totalSize)}</strong>
            </span>
            <span className="rounded-lg border bg-card px-3 py-1.5">
              <span className="text-muted-foreground">sha </span>
              <code className="font-mono text-xs">{infoQ.data?.sha?.slice(0, 12) ?? "—"}</code>
            </span>
            <span className="rounded-lg border bg-card px-3 py-1.5 text-muted-foreground">
              {nl ? "Bijgewerkt" : "Updated"} {fmtDate(repo?.updated)}
            </span>
          </div>

          <AccessPanel kind="dataset" ns={ns} name={name} gated={repo?.gated} />

          <Tabs value={tab} onValueChange={setTab}>
            <TabsList>
              <TabsTrigger value="viewer">
                <Table2 size={14} className="mr-1" /> Viewer
              </TabsTrigger>
              <TabsTrigger value="overview">{nl ? "Overzicht" : "Overview"}</TabsTrigger>
              <TabsTrigger value="files">
                Files {files.length ? <span className="ml-1 text-xs opacity-70">{files.length}</span> : null}
              </TabsTrigger>
              <TabsTrigger value="community">
                <MessageSquare size={13} className="mr-1" /> Community
              </TabsTrigger>
            </TabsList>

            <TabsContent value="viewer" className="mt-4">
              <DatasetViewer ns={ns} name={name} ready={ready} />
            </TabsContent>

            <TabsContent value="overview" className="mt-4">
              <div className="grid gap-5 lg:grid-cols-[1fr_340px]">
                <Panel title={nl ? "Dataset card" : "Dataset card"} description={readme?.path ?? "README.md"}>
                  {readmeQ.isPending && !!readme ? <Loading /> : <MarkdownLite source={readmeQ.data} />}
                </Panel>
                <div className="flex flex-col gap-4">
                  <Panel title={nl ? "Dataset metadata" : "Dataset metadata"}>
                    <div className="flex flex-col">
                      <MetadataRow label="Dataset ID">{infoQ.data?.id ?? `${ns}/${name}`}</MetadataRow>
                      <MetadataRow label="Configs">
                        <span className="font-mono text-xs">{infoQ.data?.configs ? Object.keys(infoQ.data.configs as Record<string, unknown>).join(", ") : "default"}</span>
                      </MetadataRow>
                      <MetadataRow label="Task">{repo?.task ?? infoQ.data?.cardData?.task_categories ?? "—"}</MetadataRow>
                      <MetadataRow label="License">{repo?.license ?? infoQ.data?.cardData?.license ?? "—"}</MetadataRow>
                      <MetadataRow label="Files">{fmtNumber(infoQ.data?.siblings?.length ?? files.length)}</MetadataRow>
                      <MetadataRow label="Size">{fmtBytes(totalSize)}</MetadataRow>
                    </div>
                  </Panel>
                  <Panel title={nl ? "Gebruik" : "Usage"} description="Git & Hub">
                    <div className="flex flex-col gap-2 text-xs">
                      <div className="flex items-start justify-between gap-2 rounded-md bg-muted p-2">
                        <code className="break-all">git clone {cloneUrl}</code>
                        <CopyButton text={`git clone ${cloneUrl}`} label={nl ? "Klooncommando kopiëren" : "Copy clone command"} />
                      </div>
                      <div className="flex items-start justify-between gap-2 rounded-md bg-muted p-2">
                        <code className="break-all">HF_ENDPOINT={origin} hf download {ns}/{name} --repo-type dataset</code>
                        <CopyButton
                          text={`HF_ENDPOINT=${origin} hf download ${ns}/${name} --repo-type dataset`}
                          label={nl ? "Downloadcommando kopiëren" : "Copy download command"}
                        />
                      </div>
                    </div>
                  </Panel>
                  <Panel
                    title="Croissant"
                    description={nl ? "MLCommons Croissant-metadata" : "MLCommons Croissant metadata"}
                    actions={
                      <a
                        className="text-primary inline-flex items-center gap-1 text-sm"
                        href={`/api/datasets/${encodeURIComponent(ns)}/${encodeURIComponent(name)}/croissant`}
                        download={`${name}-croissant.json`}
                      >
                        <Download size={14} />
                      </a>
                    }
                  >
                    {croissantQ.isPending ? (
                      <Loading />
                    ) : croissantQ.isError ? (
                      <p className="text-sm text-muted-foreground">{nl ? "Croissant niet beschikbaar." : "Croissant metadata unavailable."}</p>
                    ) : (
                      <pre className="rounded-md bg-muted p-2 text-[11px] overflow-auto max-h-48">{JSON.stringify(croissantQ.data, null, 2)}</pre>
                    )}
                  </Panel>
                </div>
              </div>
            </TabsContent>

            <TabsContent value="files" className="mt-4">
              <Panel title={nl ? "Bestanden" : "Files"} description={infoQ.data?.sha ? `commit ${infoQ.data.sha.slice(0, 12)}` : undefined}>
                {treeQ.isError ? (
                  <ErrorState error={treeQ.error} onRetry={() => void treeQ.refetch()} />
                ) : treeQ.isPending && ready ? (
                  <Loading />
                ) : files.length === 0 ? (
                  <p className="text-sm text-muted-foreground">{nl ? "Geen bestanden." : "No files."}</p>
                ) : (
                  <div className="rounded-lg border overflow-x-auto">
                    <Table>
                      <TableHeader>
                        <TableRow>
                          <TableHead>{nl ? "Pad" : "Path"}</TableHead>
                          <TableHead className="w-28 text-right">{nl ? "Grootte" : "Size"}</TableHead>
                          <TableHead className="w-40">SHA-256</TableHead>
                          <TableHead className="w-20" />
                        </TableRow>
                      </TableHeader>
                      <TableBody>
                        {files.map((f) => (
                          <TableRow key={f.path}>
                            <TableCell className="font-mono text-xs">
                              <button type="button" className="inline-flex items-center gap-1.5 hover:text-primary text-left" onClick={() => setInspected(f)}>
                                <FileCode2 size={14} />
                                <span>{f.path}</span>
                              </button>
                            </TableCell>
                            <TableCell className="text-right text-sm">{f.size !== undefined ? fmtBytes(f.size) : "—"}</TableCell>
                            <TableCell className="font-mono text-[11px] text-muted-foreground">{f.oid?.slice(0, 12) ?? "—"}</TableCell>
                            <TableCell className="text-right">
                              <a
                                className="text-primary inline-flex items-center"
                                href={`/datasets/${encodeURIComponent(ns)}/${encodeURIComponent(name)}/resolve/main/${f.path.split("/").map(encodeURIComponent).join("/")}`}
                              >
                                <Download size={14} />
                              </a>
                            </TableCell>
                          </TableRow>
                        ))}
                      </TableBody>
                    </Table>
                  </div>
                )}
              </Panel>
            </TabsContent>

            <TabsContent value="community" className="mt-4">
              <DiscussionsTab kind="dataset" ns={ns} name={name} />
            </TabsContent>
          </Tabs>
        </>
      )}
      {repo ? <RepoEditDialog kind="dataset" repo={repo} open={editOpen} onOpenChange={setEditOpen} /> : null}
      <DatasetFileInspector ns={ns} name={name} entry={inspected} onClose={() => setInspected(null)} />
    </section>
  );
}
