import { useQuery } from "@tanstack/react-query";
import {
  ArrowLeft,
  Boxes,
  Cpu,
  Download,
  FileCode2,
  FileText,
  Folder,
  GitBranch,
  Heart,
  MessageSquare,
  RefreshCw,
  Settings2,
} from "lucide-react";
import { useMemo, useState } from "react";
import { Link, useParams } from "react-router";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { queries } from "../api";
import { hub, type FileHeader, type GgufInfo, type SafetensorsInfo, type TreeEntry } from "../api/hub";
import { CopyButton } from "../components/CopyButton";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { AccessPanel, DiscussionsTab, LikeControl, RepoEditDialog } from "./community";
import { fmtBytes, fmtDate, fmtNumber, GatedBadge, humanParams, MarkdownLite, MetadataRow, Panel, VisibilityBadge } from "./shared";

function isTextFile(path: string) {
  const lower = path.toLowerCase();
  return /\.(md|txt|json|jsonl|ya?ml|toml|csv|tsv|py|js|ts|sh|cfg|ini|gitattributes|model|txt)$/.test(lower) || !lower.includes(".");
}

function HeaderViewer({ header }: { header: FileHeader }) {
  const nl = useI18n().locale === "nl";
  if (header.format === "safetensors") {
    const st: SafetensorsInfo = header;
    const tensors = Object.entries(st.tensors);
    return (
      <div className="flex flex-col gap-4">
        <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
          <Stat label={nl ? "Tensoren" : "Tensors"} value={fmtNumber(st.tensor_count)} />
          <Stat label={nl ? "Parameters" : "Parameters"} value={humanParams(st.total_parameters)} />
          <Stat label="Dtype" value={st.dtype ?? "—"} />
          <Stat label={nl ? "Header" : "Header"} value={fmtBytes(st.header_size)} />
        </div>
        <div className="flex flex-wrap gap-2">
          {Object.entries(st.dtypes).map(([dtype, bytes]) => (
            <Badge key={dtype} variant="secondary">
              {dtype} · {fmtBytes(bytes)}
            </Badge>
          ))}
        </div>
        <div className="rounded-lg border overflow-x-auto max-h-96">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>{nl ? "Tensor" : "Tensor"}</TableHead>
                <TableHead>Dtype</TableHead>
                <TableHead>Shape</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {tensors.slice(0, 500).map(([name, t]) => (
                <TableRow key={name}>
                  <TableCell className="font-mono text-xs">{name}</TableCell>
                  <TableCell>{t.dtype}</TableCell>
                  <TableCell className="font-mono text-xs">[{t.shape.join(", ")}]</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      </div>
    );
  }
  const g: GgufInfo = header;
  const meta = Object.entries(g.metadata ?? {});
  return (
    <div className="flex flex-col gap-4">
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
        <Stat label={nl ? "Parameters" : "Parameters"} value={humanParams(g.parameter_count)} />
        <Stat label={nl ? "Tensoren" : "Tensors"} value={fmtNumber(g.tensor_count)} />
        <Stat label="Architectuur" value={g.architecture ?? "—"} />
        <Stat label={nl ? "Context" : "Context"} value={g.context_length ? fmtNumber(g.context_length) : "—"} />
      </div>
      <div className="flex flex-wrap gap-2">
        {g.quantization ? <Badge variant="secondary">{g.quantization}</Badge> : null}
        {g.chat_template ? <Badge variant="success">chat_template</Badge> : null}
        <Badge variant="outline">GGUF v{g.version}</Badge>
        {g.name ? <Badge variant="outline">{g.name}</Badge> : null}
      </div>
      <div className="grid gap-4 lg:grid-cols-2">
        <div className="rounded-lg border overflow-auto max-h-96">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>{nl ? "Metadata" : "Metadata"}</TableHead>
                <TableHead>{nl ? "Waarde" : "Value"}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {meta.map(([k, v]) => (
                <TableRow key={k}>
                  <TableCell className="font-mono text-xs align-top">{k}</TableCell>
                  <TableCell className="font-mono text-xs break-all max-w-md">
                    {typeof v === "string" ? (v.length > 300 ? `${v.slice(0, 300)}…` : v) : JSON.stringify(v)}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
        <div className="rounded-lg border overflow-auto max-h-96">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>{nl ? "Tensor" : "Tensor"}</TableHead>
                <TableHead>Shape</TableHead>
                <TableHead>Type</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {(g.tensors ?? []).slice(0, 500).map((t) => (
                <TableRow key={t.name}>
                  <TableCell className="font-mono text-xs">{t.name}</TableCell>
                  <TableCell className="font-mono text-xs">[{t.shape?.join(", ")}]</TableCell>
                  <TableCell>{t.type}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      </div>
    </div>
  );
}

function Stat({ label, value, icon }: { label: string; value: React.ReactNode; icon?: React.ReactNode }) {
  return (
    <div className="rounded-lg border bg-card px-3 py-2">
      <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
        {icon}
        {label}
      </div>
      <div className="mt-0.5 font-semibold truncate">{value}</div>
    </div>
  );
}

function FileInspector({
  ns,
  name,
  entry,
  onClose,
}: {
  ns: string;
  name: string;
  entry: TreeEntry | null;
  onClose: () => void;
}) {
  const nl = useI18n().locale === "nl";
  const path = entry?.path ?? "";
  const lower = path.toLowerCase();
  const isHeader = lower.endsWith(".safetensors") || lower.endsWith(".gguf");
  const header = useQuery({
    queryKey: ["hub-model-header", ns, name, path],
    queryFn: () => hub.models.header(ns, name, path),
    enabled: !!entry && isHeader,
    retry: false,
  });
  const text = useQuery({
    queryKey: ["hub-model-file", ns, name, path],
    queryFn: () => hub.models.file(ns, name, "main", path),
    enabled: !!entry && !isHeader && isTextFile(path) && (entry?.size ?? 0) <= 512 * 1024,
    retry: false,
  });
  return (
    <Dialog open={!!entry} onOpenChange={(v) => !v && onClose()}>
      <DialogContent className="max-w-5xl max-h-[85vh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 break-all">
            {isHeader ? <Boxes size={18} /> : <FileText size={18} />} {path}
          </DialogTitle>
          <DialogDescription>
            {entry?.size !== undefined ? fmtBytes(entry.size) : ""} {entry?.oid ? `· ${entry.oid}` : ""}
          </DialogDescription>
        </DialogHeader>
        {isHeader ? (
          header.isPending ? (
            <Loading />
          ) : header.isError ? (
            <ErrorState error={header.error} onRetry={() => void header.refetch()} />
          ) : (
            <HeaderViewer header={header.data} />
          )
        ) : text.isPending ? (
          <Loading />
        ) : text.isError || !text.isSuccess ? (
          <div className="flex flex-col gap-3">
            <p className="text-sm text-muted-foreground">
              {nl ? "Dit bestand kan niet inline worden getoond." : "This file cannot be previewed inline."}
            </p>
            <a
              className="text-sm text-primary underline"
              href={`/api/models/${encodeURIComponent(ns)}/${encodeURIComponent(name)}/resolve/main/${entry!.path.split("/").map(encodeURIComponent).join("/")}`}
            >
              {nl ? "Bestand downloaden" : "Download file"}
            </a>
          </div>
        ) : (
          <pre className="rounded-md bg-muted p-3 overflow-auto text-xs whitespace-pre-wrap break-words">{text.data}</pre>
        )}
        <div className="flex justify-end">
          <a
            className="inline-flex items-center gap-1.5 text-sm text-primary underline"
            href={`/api/models/${encodeURIComponent(ns)}/${encodeURIComponent(name)}/resolve/main/${path.split("/").map(encodeURIComponent).join("/")}`}
          >
            <Download size={14} /> {nl ? "Downloaden" : "Download"}
          </a>
        </div>
      </DialogContent>
    </Dialog>
  );
}

export function ModelDetailPage() {
  const { ns = "", name = "" } = useParams();
  const { locale } = useI18n();
  const nl = locale === "nl";
  const [tab, setTab] = useState("overview");
  const [editOpen, setEditOpen] = useState(false);
  const [inspected, setInspected] = useState<TreeEntry | null>(null);
  const [headerFile, setHeaderFile] = useState("");
  const me = useQuery(queries.me());
  const repoQ = useQuery({ queryKey: ["hub-repo", "model", ns, name], queryFn: () => hub.repos.get("model", ns, name) });
  const infoQ = useQuery({ queryKey: ["hub-model-info", ns, name], queryFn: () => hub.models.info(ns, name), retry: false });
  const indexQ = useQuery({ queryKey: ["hub-model-index", ns, name], queryFn: () => hub.models.index(ns, name), retry: false });
  const ready = indexQ.isSuccess;
  const treeQ = useQuery({
    queryKey: ["hub-model-tree", ns, name],
    queryFn: () => hub.models.tree(ns, name, "main", true),
    enabled: ready,
  });
  const quantsQ = useQuery({
    queryKey: ["hub-model-quants", ns, name],
    queryFn: () => hub.models.quants(ns, name),
    enabled: ready,
  });
  const depsQ = useQuery({
    queryKey: ["hub-model-deps", ns, name],
    queryFn: () => hub.models.dependencies(ns, name),
    enabled: ready,
  });
  const files = useMemo(() => treeQ.data ?? [], [treeQ.data]);
  const readme = files.find((f) => f.type === "file" && f.path.toLowerCase() === "readme.md");
  const readmeQ = useQuery({
    queryKey: ["hub-model-readme", ns, name],
    queryFn: () => hub.models.file(ns, name, "main", readme!.path),
    enabled: !!readme && ready,
    retry: false,
  });
  const headerCandidates = useMemo(
    () => files.filter((f) => f.type === "file" && /\.(gguf|safetensors)$/i.test(f.path)),
    [files],
  );
  const selectedHeader = headerFile || headerCandidates[0]?.path || "";
  const headerQ = useQuery({
    queryKey: ["hub-model-header", ns, name, selectedHeader, "metadata"],
    queryFn: () => hub.models.header(ns, name, selectedHeader),
    enabled: tab === "metadata" && !!selectedHeader,
    retry: false,
  });
  const repo = repoQ.data;
  const info = infoQ.data;
  const index = indexQ.data;
  const isOwner = !!repo && (me.data?.is_admin === true || me.data?.username === repo.owner);
  const host = typeof window !== "undefined" ? window.location.host : "localhost";
  const origin = typeof window !== "undefined" ? window.location.origin : "";
  const cloneUrl = `${origin}/${ns}/${name}.git`;
  const totalSize = files.reduce((sum, f) => sum + (f.size ?? 0), 0);
  if (repoQ.isError && indexQ.isError) {
    return (
      <section className="flex flex-col gap-4">
        <Button variant="ghost" size="sm" asChild>
          <Link to="/models">
            <ArrowLeft size={15} /> {nl ? "Modellen" : "Models"}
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
          <Link to="/models">
            <ArrowLeft size={15} /> {nl ? "Modellen" : "Models"}
          </Link>
        </Button>
        <span>/</span>
        <span className="font-mono">{ns}/{name}</span>
      </div>
      <div className="flex flex-col gap-4 md:flex-row md:items-start md:justify-between">
        <div className="flex items-start gap-4 min-w-0">
          <div className="hidden sm:flex h-14 w-14 shrink-0 items-center justify-center rounded-xl bg-gradient-to-br from-sky-500/15 to-indigo-500/10 text-sky-600 dark:text-sky-300">
            <Cpu size={28} />
          </div>
          <div className="min-w-0">
            <h1 className="text-2xl font-semibold tracking-tight break-all">{ns}/{name}</h1>
            <p className="mt-1 text-sm text-muted-foreground max-w-3xl">
              {repo?.description || (indexQ.isSuccess ? (nl ? "Geen omschrijving." : "No description.") : nl ? "Nog geen commit gepusht." : "No commit pushed yet.")}
            </p>
            <div className="mt-2 flex flex-wrap items-center gap-1.5">
              {repo ? <VisibilityBadge visibility={repo.visibility} /> : null}
              {repo?.gated || index?.gated ? <GatedBadge gated={repo?.gated ?? true} /> : null}
              {repo?.task ?? index?.task ? <Badge variant="outline">{repo?.task ?? index?.task}</Badge> : null}
              {repo?.library ?? index?.library ? <Badge variant="secondary">{repo?.library ?? index?.library}</Badge> : null}
              {repo?.license ?? index?.license ? <Badge variant="outline">{repo?.license ?? index?.license}</Badge> : null}
              {(repo?.tags ?? []).map((t) => (
                <Badge key={t} variant="ghost">
                  #{t}
                </Badge>
              ))}
            </div>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2 shrink-0">
          <LikeControl kind="model" ns={ns} name={name} />
          <Button variant="outline" size="sm" onClick={() => void Promise.all([repoQ.refetch(), indexQ.refetch(), treeQ.refetch()])}>
            <RefreshCw size={15} className={repoQ.isFetching || indexQ.isFetching ? "animate-spin" : ""} />
          </Button>
          {isOwner ? (
            <Button variant="outline" size="sm" onClick={() => setEditOpen(true)}>
              <Settings2 size={15} /> {nl ? "Instellingen" : "Settings"}
            </Button>
          ) : null}
        </div>
      </div>

      {repoQ.isPending && indexQ.isPending ? (
        <Loading />
      ) : (
        <>
          <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 xl:grid-cols-5">
            <Stat label={nl ? "Downloads" : "Downloads"} value={fmtNumber(index?.downloads ?? repo?.downloads ?? 0)} icon={<Download size={13} />} />
            <Stat label={nl ? "Likes" : "Likes"} value={fmtNumber(index?.likes ?? repo?.likes ?? 0)} icon={<Heart size={13} />} />
            <Stat label={nl ? "Bestanden" : "Files"} value={fmtNumber(index?.files ?? files.length)} icon={<FileCode2 size={13} />} />
            <Stat label={nl ? "Grootte" : "Size"} value={fmtBytes(totalSize || info?.usedStorage)} />
            <Stat label="Commit" value={<span className="font-mono text-xs">{index?.commit?.slice(0, 12) ?? info?.sha?.slice(0, 12) ?? "—"}</span>} icon={<GitBranch size={13} />} />
          </div>

          {!ready && !indexQ.isPending ? (
            <Alert>
              <AlertTitle>{nl ? "Nog geen model-snapshot" : "No model snapshot yet"}</AlertTitle>
              <AlertDescription className="flex flex-col gap-2">
                <span>
                  {nl
                    ? "Deze repository is aangemaakt maar er is nog niets gepusht. Gebruik de Hub API of Git met LFS om bestanden te uploaden."
                    : "This repository exists but has no commit yet. Push files with the Hub API or Git LFS."}
                </span>
                <div className="flex flex-col gap-1 text-xs">
                  <code>git clone {cloneUrl}</code>
                  <code>hf upload {ns}/{name} ./local-folder</code>
                </div>
              </AlertDescription>
            </Alert>
          ) : null}

          <AccessPanel kind="model" ns={ns} name={name} gated={repo?.gated} />

          <Tabs value={tab} onValueChange={setTab}>
            <TabsList>
              <TabsTrigger value="overview">{nl ? "Overzicht" : "Overview"}</TabsTrigger>
              <TabsTrigger value="files">
                Files {files.length ? <span className="ml-1 text-xs opacity-70">{files.length}</span> : null}
              </TabsTrigger>
              <TabsTrigger value="quants">
                Quants {quantsQ.data?.quants?.length ? <span className="ml-1 text-xs opacity-70">{quantsQ.data.quants.length}</span> : null}
              </TabsTrigger>
              <TabsTrigger value="metadata">{nl ? "Metadata" : "Metadata"}</TabsTrigger>
              <TabsTrigger value="community">
                <MessageSquare size={13} className="mr-1" /> Community
              </TabsTrigger>
            </TabsList>

            <TabsContent value="overview" className="mt-4">
              <div className="grid gap-5 lg:grid-cols-[1fr_340px]">
                <Panel title={nl ? "Model card" : "Model card"} description={readme?.path ?? "README.md"}>
                  {readmeQ.isPending && !!readme ? <Loading /> : <MarkdownLite source={readmeQ.data} />}
                </Panel>
                <div className="flex flex-col gap-4">
                  <Panel title={nl ? "Model metadata" : "Model metadata"}>
                    <div className="flex flex-col">
                      <MetadataRow label="Architectuur">{index?.architecture ?? info?.config?.model_type ?? "—"}</MetadataRow>
                      <MetadataRow label="Dtype">{index?.dtype ?? "—"}</MetadataRow>
                      <MetadataRow label={nl ? "Kwantizatie" : "Quantization"}>{index?.quantization ?? "—"}</MetadataRow>
                      <MetadataRow label={nl ? "Contextvenster" : "Context length"}>{index?.context_length ? fmtNumber(index.context_length) : "—"}</MetadataRow>
                      <MetadataRow label={nl ? "Parameters" : "Parameters"}>{humanParams(index?.parameter_count)}</MetadataRow>
                      <MetadataRow label={nl ? "Tensoren" : "Tensors"}>{fmtNumber(index?.tensor_count)}</MetadataRow>
                      <MetadataRow label="Chat template">{index?.chat_template ? "yes" : "no"}</MetadataRow>
                      <MetadataRow label="Formats">
                        <span className="flex flex-wrap gap-1 justify-end">
                          {(index?.formats ?? []).map((f) => (
                            <Badge key={f} variant="secondary">
                              {f}
                            </Badge>
                          ))}
                        </span>
                      </MetadataRow>
                    </div>
                  </Panel>
                  <Panel title={nl ? "Gebruik" : "Usage"} description="Git">
                    <div className="flex flex-col gap-2 text-xs">
                      <div className="flex items-start justify-between gap-2 rounded-md bg-muted p-2">
                        <code className="break-all">git clone {cloneUrl}</code>
                        <CopyButton text={`git clone ${cloneUrl}`} label={nl ? "Klooncommando kopiëren" : "Copy clone command"} />
                      </div>
                      <div className="flex items-start justify-between gap-2 rounded-md bg-muted p-2">
                        <code className="break-all">HF_ENDPOINT={origin} hf download {ns}/{name}</code>
                        <CopyButton text={`HF_ENDPOINT=${origin} hf download ${ns}/${name}`} label={nl ? "Downloadcommando kopiëren" : "Copy download command"} />
                      </div>
                    </div>
                  </Panel>
                </div>
              </div>
            </TabsContent>

            <TabsContent value="files" className="mt-4">
              <Panel
                title={nl ? "Bestanden" : "Files"}
                description={index?.commit ? `commit ${index.commit.slice(0, 12)} · ${fmtNumber(files.length)} ${nl ? "bestanden" : "files"}` : undefined}
              >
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
                          <TableHead className="w-40">OID</TableHead>
                          <TableHead className="w-20" />
                        </TableRow>
                      </TableHeader>
                      <TableBody>
                        {files.map((f) => (
                          <TableRow key={f.path}>
                            <TableCell className="font-mono text-xs">
                              <button type="button" className="inline-flex items-center gap-1.5 hover:text-primary text-left" onClick={() => setInspected(f)}>
                                {f.type === "directory" ? <Folder size={14} /> : <FileCode2 size={14} />}
                                <span>{f.path}</span>
                                {f.lfs ? <Badge variant="outline" className="ml-1">LFS</Badge> : null}
                              </button>
                            </TableCell>
                            <TableCell className="text-right text-sm">{f.size !== undefined ? fmtBytes(f.size) : "—"}</TableCell>
                            <TableCell className="font-mono text-[11px] text-muted-foreground">{f.oid?.slice(0, 12) ?? "—"}</TableCell>
                            <TableCell className="text-right">
                              <a
                                className="text-primary inline-flex items-center"
                                title={nl ? "Downloaden" : "Download"}
                                href={`/api/models/${encodeURIComponent(ns)}/${encodeURIComponent(name)}/resolve/main/${f.path.split("/").map(encodeURIComponent).join("/")}`}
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

            <TabsContent value="quants" className="mt-4">
              <Panel
                title="GGUF quantizations"
                description={nl ? "Kies een kwantisatie of gebruik de tag direct met Ollama." : "Pick a quantization or use the tag directly with Ollama."}
              >
                {quantsQ.isError ? (
                  <ErrorState error={quantsQ.error} onRetry={() => void quantsQ.refetch()} />
                ) : quantsQ.isPending && ready ? (
                  <Loading />
                ) : !quantsQ.data?.quants?.length ? (
                  <p className="text-sm text-muted-foreground">{nl ? "Geen GGUF-bestanden gevonden in dit model." : "No GGUF files in this model."}</p>
                ) : (
                  <div className="grid gap-3 md:grid-cols-2">
                    {quantsQ.data.quants.map((q) => {
                      const cmd = `ollama pull ${host}/${ns}/${name}:${q.quant}`;
                      return (
                        <div key={q.quant} className="rounded-lg border p-3 flex flex-col gap-2">
                          <div className="flex items-center justify-between gap-2">
                            <div className="flex items-center gap-2">
                              <Badge variant="default">{q.quant}</Badge>
                              <span className="text-sm text-muted-foreground">{fmtBytes(q.total_bytes)}</span>
                            </div>
                            <span className="text-xs text-muted-foreground">{q.files.length} {nl ? "bestand(en)" : "file(s)"}</span>
                          </div>
                          <div className="flex items-center justify-between gap-2 rounded-md bg-muted p-2">
                            <code className="text-xs break-all">{cmd}</code>
                            <CopyButton text={cmd} label={nl ? "Ollama-commando kopiëren" : "Copy Ollama command"} />
                          </div>
                          <div className="text-xs text-muted-foreground font-mono break-all">{q.files.map((f) => f.path).join(", ")}</div>
                        </div>
                      );
                    })}
                  </div>
                )}
              </Panel>
            </TabsContent>

            <TabsContent value="metadata" className="mt-4">
              <div className="grid gap-5 lg:grid-cols-[340px_1fr]">
                <div className="flex flex-col gap-4">
                  <Panel title={nl ? "Index" : "Index"} description="Arsenal model index">
                    <div className="flex flex-col">
                      <MetadataRow label="Repository">{index?.model ?? `${ns}/${name}`}</MetadataRow>
                      <MetadataRow label="Commit">
                        <span className="font-mono text-xs">{index?.commit ?? "—"}</span>
                      </MetadataRow>
                      <MetadataRow label={nl ? "Aangemaakt" : "Created"}>{fmtDate(index?.created)}</MetadataRow>
                      <MetadataRow label={nl ? "Gewichten" : "Weight files"}>{fmtNumber(index?.weights)}</MetadataRow>
                      <MetadataRow label="Safetensors">{index?.safetensors ? `${index.safetensors.total ?? 0} params` : "—"}</MetadataRow>
                      <MetadataRow label="GGUF">{index?.gguf ? `${index.gguf.tensor_count} tensors` : "—"}</MetadataRow>
                    </div>
                  </Panel>
                  <Panel
                    title={nl ? "Afhankelijkheden" : "Dependencies"}
                    description={nl ? "Automatisch gedetecteerd uit config.json en adapters" : "Detected from config.json and adapters"}
                  >
                    {depsQ.isPending && ready ? (
                      <Loading />
                    ) : !depsQ.data?.needs?.length ? (
                      <p className="text-sm text-muted-foreground">{nl ? "Geen afhankelijkheden gevonden." : "No dependencies found."}</p>
                    ) : (
                      <div className="flex flex-col gap-2">
                        {depsQ.data.needs.map((d, i) => (
                          <div key={`${d.repo}-${i}`} className="flex items-center justify-between gap-2 rounded-md border p-2 text-sm">
                            <span className="font-mono text-xs break-all">{d.repo}</span>
                            <Badge variant="outline">{d.kind}</Badge>
                          </div>
                        ))}
                      </div>
                    )}
                  </Panel>
                </div>
                <Panel
                  title={nl ? "Bestandsheader" : "File header"}
                  description={nl ? "Safetensors- of GGUF-header inspecteren" : "Inspect a safetensors or GGUF header"}
                  actions={
                    headerCandidates.length ? (
                      <NativeSelect value={selectedHeader} onChange={(e) => setHeaderFile(e.target.value)} aria-label={nl ? "Kies bestand" : "Choose file"}>
                        {headerCandidates.map((f) => (
                          <NativeSelectOption key={f.path} value={f.path}>
                            {f.path}
                          </NativeSelectOption>
                        ))}
                      </NativeSelect>
                    ) : null
                  }
                >
                  {!headerCandidates.length ? (
                    <p className="text-sm text-muted-foreground">{nl ? "Geen GGUF- of safetensors-bestanden." : "No GGUF or safetensors files."}</p>
                  ) : headerQ.isPending ? (
                    <Loading />
                  ) : headerQ.isError ? (
                    <ErrorState error={headerQ.error} onRetry={() => void headerQ.refetch()} />
                  ) : headerQ.data ? (
                    <HeaderViewer header={headerQ.data} />
                  ) : null}
                </Panel>
              </div>
            </TabsContent>

            <TabsContent value="community" className="mt-4">
              <DiscussionsTab kind="model" ns={ns} name={name} />
            </TabsContent>
          </Tabs>
        </>
      )}

      {repo ? <RepoEditDialog kind="model" repo={repo} open={editOpen} onOpenChange={setEditOpen} /> : null}
      <FileInspector ns={ns} name={name} entry={inspected} onClose={() => setInspected(null)} />
    </section>
  );
}
