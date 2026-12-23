import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  ArrowUpRight,
  Boxes,
  CheckCircle2,
  CloudDownload,
  Database,
  ExternalLink,
  FileArchive,
  RefreshCw,
  X,
} from "lucide-react";
import { useMemo, useState, type FormEvent } from "react";
import { Link, useSearchParams } from "react-router";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent } from "@indentia/ui/primitives/card";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { Tabs, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { Textarea } from "@indentia/ui/primitives/textarea";
import {
  hub,
  type HfImportInput,
  type HfPreview,
  type ImportJob,
  type S3ImportInput,
  type S3Preview,
} from "../api/hub";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { fmtBytes, fmtDate, Panel } from "./shared";

const active = (j: ImportJob) => j.state === "queued" || j.state === "running";

function JobStateBadge({ state }: { state: ImportJob["state"] }) {
  const nl = useI18n().locale === "nl";
  const label: Record<ImportJob["state"], string> = {
    queued: nl ? "in wachtrij" : "queued",
    running: nl ? "bezig" : "running",
    completed: nl ? "voltooid" : "completed",
    failed: nl ? "mislukt" : "failed",
    cancelled: nl ? "geannuleerd" : "cancelled",
  };
  const variant =
    state === "completed" ? "success" : state === "failed" ? "destructive" : state === "cancelled" ? "outline" : "secondary";
  return <Badge variant={variant}>{label[state]}</Badge>;
}

function JobProgress({ job }: { job: ImportJob }) {
  const pct =
    job.bytes_total > 0
      ? Math.min(100, (job.bytes_done / job.bytes_total) * 100)
      : job.total_files > 0
        ? Math.min(100, (job.completed_files / job.total_files) * 100)
        : 0;
  return (
    <div className="flex flex-col gap-1">
      <div className="h-2 w-full overflow-hidden rounded-full bg-muted" role="progressbar" aria-valuenow={Math.round(pct)} aria-valuemin={0} aria-valuemax={100}>
        <div
          className={`h-full rounded-full transition-all ${job.state === "failed" ? "bg-destructive" : job.state === "completed" ? "bg-emerald-500" : "bg-primary"}`}
          style={{ width: `${pct}%` }}
        />
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
        <span>
          {job.completed_files}/{job.total_files} files · {fmtBytes(job.bytes_done)}
          {job.bytes_total ? ` / ${fmtBytes(job.bytes_total)}` : ""} · {pct.toFixed(1)}%
        </span>
        {job.current_path && active(job) ? <span className="font-mono truncate max-w-md">{job.current_path}</span> : null}
      </div>
    </div>
  );
}

function ImportJobs() {
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const [showAll, setShowAll] = useState(false);
  const jobs = useQuery({
    queryKey: ["hub-imports"],
    queryFn: () => hub.imports.list(),
    refetchInterval: (q) => ((q.state.data?.items ?? []).some(active) ? 2000 : false),
  });
  const cancel = useMutation({
    mutationFn: (id: string) => hub.imports.cancel(id),
    onSuccess: () => void client.invalidateQueries({ queryKey: ["hub-imports"] }),
  });
  const items = useMemo(() => {
    const all = jobs.data?.items ?? [];
    return showAll ? all : all.slice(0, 20);
  }, [jobs.data, showAll]);
  return (
    <Panel
      title={
        <span className="flex items-center gap-2">
          <FileArchive size={17} /> {nl ? "Importtaken" : "Import jobs"}
          {(jobs.data?.items ?? []).length ? (
            <Badge variant="secondary">{(jobs.data?.items ?? []).length}</Badge>
          ) : null}
        </span>
      }
      description={nl ? "Voortgang van S3- en Hugging Face-imports, opgeslagen in IndentiaDB." : "Progress of S3 and Hugging Face imports, stored in IndentiaDB."}
      actions={
        <Button variant="outline" size="sm" onClick={() => void jobs.refetch()} disabled={jobs.isFetching}>
          <RefreshCw size={14} className={jobs.isFetching ? "animate-spin" : ""} />
        </Button>
      }
    >
      {jobs.isError ? (
        <ErrorState error={jobs.error} onRetry={() => void jobs.refetch()} />
      ) : jobs.isPending ? (
        <Loading />
      ) : items.length === 0 ? (
        <p className="py-6 text-center text-sm text-muted-foreground">
          {nl ? "Nog geen imports gestart." : "No imports started yet."}
        </p>
      ) : (
        <div className="flex flex-col gap-3">
          {items.map((job) => (
            <div key={job.id} className="rounded-lg border bg-card p-3">
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div className="flex items-start gap-3 min-w-0">
                  <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-muted">
                    {job.kind === "s3" ? <Database size={17} /> : <CloudDownload size={17} />}
                  </div>
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-2">
                      <Badge variant="outline">{job.kind === "s3" ? "S3" : "Hugging Face"}</Badge>
                      <Link
                        to={`/${job.repo_type === "dataset" ? "datasets" : "models"}/${encodeURIComponent(job.namespace)}/${encodeURIComponent(job.name)}`}
                        className="font-mono text-sm font-medium hover:text-primary break-all"
                      >
                        {job.repo_type}/{job.namespace}/{job.name}
                      </Link>
                      <JobStateBadge state={job.state} />
                    </div>
                    <div className="mt-0.5 text-xs text-muted-foreground break-all">
                      {job.url} · {fmtDate(job.created)}
                      {job.actor ? ` · ${job.actor}` : ""}
                    </div>
                  </div>
                </div>
                <div className="flex items-center gap-1.5">
                  {job.result?.repo_url ? (
                    <Button asChild size="xs" variant="outline">
                      <Link to={job.result.repo_url}>
                        <ExternalLink size={13} /> {nl ? "Openen" : "Open"}
                      </Link>
                    </Button>
                  ) : null}
                  {active(job) ? (
                    <Button size="xs" variant="ghost" onClick={() => cancel.mutate(job.id)} disabled={cancel.isPending} aria-label={nl ? "Import annuleren" : "Cancel import"}>
                      <X size={13} /> {nl ? "Annuleren" : "Cancel"}
                    </Button>
                  ) : null}
                </div>
              </div>
              <div className="mt-3">
                {job.state === "completed" ? (
                  <div className="flex flex-wrap items-center gap-2 text-xs text-emerald-700 dark:text-emerald-300">
                    <CheckCircle2 size={14} />
                    {nl ? "Import voltooid" : "Import completed"}
                    {job.result?.commit ? <span className="font-mono text-muted-foreground">commit {job.result.commit.slice(0, 12)}</span> : null}
                    {job.result?.files !== undefined ? <span className="text-muted-foreground">· {job.result.files} files</span> : null}
                  </div>
                ) : job.state === "failed" ? (
                  <div className="flex items-start gap-2 text-xs text-destructive">
                    <AlertCircle size={14} className="mt-0.5 shrink-0" />
                    <span className="break-words">{job.error ?? "Import failed"}</span>
                  </div>
                ) : (
                  <JobProgress job={job} />
                )}
              </div>
            </div>
          ))}
          {(jobs.data?.items ?? []).length > 20 ? (
            <div>
              <Button variant="ghost" size="sm" onClick={() => setShowAll((v) => !v)}>
                {showAll ? (nl ? "Minder tonen" : "Show less") : nl ? "Alles tonen" : "Show all"}
              </Button>
            </div>
          ) : null}
        </div>
      )}
    </Panel>
  );
}

function FilePreviewTable({
  files,
  truncated,
  total,
}: {
  files: { path: string; size: number; lfs: boolean }[];
  truncated: boolean;
  total: number;
}) {
  const nl = useI18n().locale === "nl";
  return (
    <div className="flex flex-col gap-2">
      <div className="rounded-lg border overflow-auto max-h-64">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{nl ? "Pad" : "Path"}</TableHead>
              <TableHead className="w-28 text-right">{nl ? "Grootte" : "Size"}</TableHead>
              <TableHead className="w-20" />
            </TableRow>
          </TableHeader>
          <TableBody>
            {files.map((f) => (
              <TableRow key={f.path}>
                <TableCell className="font-mono text-xs break-all">{f.path}</TableCell>
                <TableCell className="text-right text-xs">{fmtBytes(f.size)}</TableCell>
                <TableCell>{f.lfs ? <Badge variant="outline">LFS</Badge> : null}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>
      {truncated ? (
        <p className="text-xs text-muted-foreground">
          {nl ? `Eerste ${files.length} van ${total} bestanden getoond.` : `Showing first ${files.length} of ${total} files.`}
        </p>
      ) : null}
    </div>
  );
}

function DestinationFields({
  namespace,
  setName,
  name,
  setRepoName,
  repoType,
  setRepoType,
  visibility,
  setVisibility,
  description,
  setDescription,
  license,
  setLicense,
  task,
  setTask,
  library,
  setLibrary,
  tags,
  setTags,
  lockType = false,
}: {
  namespace: string;
  setName: (v: string) => void;
  name: string;
  setRepoName: (v: string) => void;
  repoType: "model" | "dataset";
  setRepoType: (v: "model" | "dataset") => void;
  visibility: string;
  setVisibility: (v: string) => void;
  description: string;
  setDescription: (v: string) => void;
  license: string;
  setLicense: (v: string) => void;
  task: string;
  setTask: (v: string) => void;
  library: string;
  setLibrary: (v: string) => void;
  tags: string;
  setTags: (v: string) => void;
  lockType?: boolean;
}) {
  const nl = useI18n().locale === "nl";
  return (
    <div className="flex flex-col gap-4">
      <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <Field>
          <FieldLabel htmlFor="import-ns">Namespace</FieldLabel>
          <Input id="import-ns" value={namespace} onChange={(e) => setName(e.target.value)} placeholder="acme" />
        </Field>
        <Field>
          <FieldLabel htmlFor="import-name">{nl ? "Repository" : "Repository"}</FieldLabel>
          <Input id="import-name" value={name} onChange={(e) => setRepoName(e.target.value)} placeholder="model-name" />
        </Field>
        <Field>
          <FieldLabel htmlFor="import-type">{nl ? "Type" : "Type"}</FieldLabel>
          <NativeSelect id="import-type" value={repoType} disabled={lockType} onChange={(e) => setRepoType(e.target.value as "model" | "dataset")}>
            <NativeSelectOption value="model">Model</NativeSelectOption>
            <NativeSelectOption value="dataset">Dataset</NativeSelectOption>
          </NativeSelect>
        </Field>
        <Field>
          <FieldLabel htmlFor="import-vis">{nl ? "Zichtbaarheid" : "Visibility"}</FieldLabel>
          <NativeSelect id="import-vis" value={visibility} onChange={(e) => setVisibility(e.target.value)}>
            <NativeSelectOption value="public">Public</NativeSelectOption>
            <NativeSelectOption value="internal">Internal</NativeSelectOption>
            <NativeSelectOption value="private">Private</NativeSelectOption>
          </NativeSelect>
        </Field>
      </div>
      <details className="rounded-lg border p-3">
        <summary className="cursor-pointer text-sm font-medium">{nl ? "Metadata (optioneel)" : "Metadata (optional)"}</summary>
        <div className="mt-4 grid gap-4 sm:grid-cols-2">
          <Field>
            <FieldLabel htmlFor="import-license">License</FieldLabel>
            <Input id="import-license" value={license} onChange={(e) => setLicense(e.target.value)} placeholder="mit" />
          </Field>
          <Field>
            <FieldLabel htmlFor="import-task">Pipeline tag</FieldLabel>
            <Input id="import-task" value={task} onChange={(e) => setTask(e.target.value)} placeholder="text-generation" />
          </Field>
          <Field>
            <FieldLabel htmlFor="import-library">Library</FieldLabel>
            <Input id="import-library" value={library} onChange={(e) => setLibrary(e.target.value)} placeholder="transformers" />
          </Field>
          <Field>
            <FieldLabel htmlFor="import-tags">Tags</FieldLabel>
            <Input id="import-tags" value={tags} onChange={(e) => setTags(e.target.value)} placeholder="llama, gguf" />
          </Field>
          <Field className="sm:col-span-2">
            <FieldLabel htmlFor="import-desc">{nl ? "Omschrijving" : "Description"}</FieldLabel>
            <Textarea id="import-desc" rows={2} value={description} onChange={(e) => setDescription(e.target.value)} />
          </Field>
        </div>
      </details>
    </div>
  );
}

function S3ImportForm({ onStarted }: { onStarted: () => void }) {
  const nl = useI18n().locale === "nl";
  const [s3Url, setS3Url] = useState("");
  const [endpoint, setEndpoint] = useState("http://10.10.0.7:7480");
  const [region, setRegion] = useState("us-east-1");
  const [accessKey, setAccessKey] = useState("");
  const [secretKey, setSecretKey] = useState("");
  const [namespace, setNamespace] = useState("");
  const [name, setName] = useState("");
  const [repoType, setRepoType] = useState<"model" | "dataset">("model");
  const [visibility, setVisibility] = useState("public");
  const [description, setDescription] = useState("");
  const [license, setLicense] = useState("");
  const [task, setTask] = useState("");
  const [library, setLibrary] = useState("");
  const [tags, setTags] = useState("");
  const [preview, setPreview] = useState<S3Preview | null>(null);
  const [startedId, setStartedId] = useState<string | null>(null);

  function source(): S3ImportInput {
    return {
      s3_url: s3Url.trim() || undefined,
      endpoint: endpoint.trim(),
      region: region.trim() || undefined,
      access_key_id: accessKey.trim() || undefined,
      secret_access_key: secretKey || undefined,
    };
  }
  function dest(): Omit<S3ImportInput, "endpoint"> {
    return {
      repo_type: repoType,
      namespace: namespace.trim() || undefined,
      name: name.trim() || undefined,
      visibility,
      description: description.trim() || undefined,
      license: license.trim() || undefined,
      task: task.trim() || undefined,
      library: library.trim() || undefined,
      tags: tags
        .split(",")
        .map((t) => t.trim())
        .filter(Boolean),
    };
  }
  const inspect = useMutation({
    mutationFn: () => hub.imports.s3Preview(source()),
    onSuccess: (p) => {
      setPreview(p);
      if (!namespace && p.suggestions.namespace) setNamespace(p.suggestions.namespace);
      if (!name && p.suggestions.name) setName(p.suggestions.name);
    },
  });
  const start = useMutation({
    mutationFn: () => hub.imports.startS3({ ...source(), ...dest() }),
    onSuccess: (job) => {
      setStartedId(job.id);
      setSecretKey("");
      setAccessKey("");
      onStarted();
    },
  });
  function submitInspect(e: FormEvent) {
    e.preventDefault();
    if (inspect.isPending) return;
    start.reset();
    inspect.mutate();
  }
  function submitStart(e: FormEvent) {
    e.preventDefault();
    if (start.isPending) return;
    start.mutate();
  }
  return (
    <div className="grid gap-5 lg:grid-cols-[1.15fr_0.85fr]">
      <Card>
        <CardContent className="pt-5 flex flex-col gap-4">
          <form onSubmit={submitInspect} className="flex flex-col gap-4">
            <Field>
              <FieldLabel htmlFor="s3-url">S3 URL</FieldLabel>
              <Input
                id="s3-url"
                value={s3Url}
                onChange={(e) => setS3Url(e.target.value)}
                placeholder="s3://deepseek-v41-flash-uncensored-archives/OpenUncensored/DeepSeek-V4.1-Flash-1214-Uncensored/fd9ada7b1790658c30f1b930e5bcff3ca2d0a409/"
              />
              <p className="text-xs text-muted-foreground mt-1">
                {nl
                  ? "Bucket en prefix; een 40-hex revisiesegment wordt automatisch herkend."
                  : "Bucket and prefix; a 40-hex revision segment is detected automatically."}
              </p>
            </Field>
            <div className="grid gap-4 sm:grid-cols-[1fr_160px]">
              <Field>
                <FieldLabel htmlFor="s3-endpoint">Endpoint</FieldLabel>
                <Input id="s3-endpoint" required value={endpoint} onChange={(e) => setEndpoint(e.target.value)} placeholder="http://10.10.0.7:7480" />
              </Field>
              <Field>
                <FieldLabel htmlFor="s3-region">Region</FieldLabel>
                <Input id="s3-region" value={region} onChange={(e) => setRegion(e.target.value)} placeholder="us-east-1" />
              </Field>
            </div>
            <div className="grid gap-4 sm:grid-cols-2">
              <Field>
                <FieldLabel htmlFor="s3-access">Access key ID</FieldLabel>
                <Input
                  id="s3-access"
                  autoComplete="off"
                  value={accessKey}
                  onChange={(e) => setAccessKey(e.target.value)}
                  placeholder={nl ? "leeg = server env" : "empty = server env"}
                />
              </Field>
              <Field>
                <FieldLabel htmlFor="s3-secret">Secret access key</FieldLabel>
                <Input
                  id="s3-secret"
                  type="password"
                  autoComplete="new-password"
                  value={secretKey}
                  onChange={(e) => setSecretKey(e.target.value)}
                  placeholder={nl ? "leeg = server env" : "empty = server env"}
                />
              </Field>
            </div>
            <p className="text-xs text-muted-foreground">
              {nl
                ? "Credentials worden alleen voor deze taak in het geheugen gebruikt en nooit in IndentiaDB opgeslagen. Laat leeg om AWS_ACCESS_KEY_ID / AWS_SECRET_ACCESS_KEY van de server te gebruiken."
                : "Credentials are only held in memory for this job and never stored in IndentiaDB. Leave empty to use the server's AWS_ACCESS_KEY_ID / AWS_SECRET_ACCESS_KEY."}
            </p>
            <div className="flex flex-wrap items-center gap-2">
              <Button type="submit" variant="outline" disabled={inspect.isPending || !endpoint.trim() || (!s3Url.trim())}>
                <RefreshCw size={15} className={inspect.isPending ? "animate-spin" : ""} />
                {nl ? "Bucket inspecteren" : "Inspect bucket"}
              </Button>
            </div>
          </form>
          {inspect.error ? (
            <Alert variant="destructive" role="alert">
              <AlertTitle>{nl ? "S3-inspectie mislukt" : "S3 inspection failed"}</AlertTitle>
              <AlertDescription>{inspect.error.message}</AlertDescription>
            </Alert>
          ) : null}
          {preview ? (
            <div className="rounded-lg border p-3 flex flex-col gap-2 text-sm">
              <div className="flex flex-wrap items-center gap-2">
                <Badge variant="secondary">{nl ? "Bucket bereikbaar" : "Bucket reachable"}</Badge>
                <code className="text-xs break-all">{preview.s3_url}</code>
              </div>
              <div className="flex flex-wrap gap-4 text-xs text-muted-foreground">
                <span>
                  <strong className="text-foreground">{preview.total_files}</strong> {nl ? "objecten" : "objects"}
                </span>
                <span>
                  <strong className="text-foreground">{fmtBytes(preview.total_bytes)}</strong>
                </span>
                {preview.suggestions.revision ? (
                  <span>
                    revision <code>{preview.suggestions.revision.slice(0, 12)}</code>
                  </span>
                ) : null}
              </div>
              <FilePreviewTable files={preview.files} truncated={preview.truncated} total={preview.total_files} />
            </div>
          ) : null}
        </CardContent>
      </Card>
      <Card>
        <CardContent className="pt-5">
          <form onSubmit={submitStart} className="flex flex-col gap-4">
            <DestinationFields
              namespace={namespace}
              setName={setNamespace}
              name={name}
              setRepoName={setName}
              repoType={repoType}
              setRepoType={setRepoType}
              visibility={visibility}
              setVisibility={setVisibility}
              description={description}
              setDescription={setDescription}
              license={license}
              setLicense={setLicense}
              task={task}
              setTask={setTask}
              library={library}
              setLibrary={setLibrary}
              tags={tags}
              setTags={setTags}
            />
            {start.error ? (
              <Alert variant="destructive" role="alert">
                <AlertTitle>{nl ? "Import starten mislukt" : "Could not start import"}</AlertTitle>
                <AlertDescription>{start.error.message}</AlertDescription>
              </Alert>
            ) : null}
            {startedId ? (
              <Alert>
                <AlertDescription>
                  {nl ? "Importtaak gestart: " : "Import job started: "}
                  <code>{startedId}</code>
                </AlertDescription>
              </Alert>
            ) : null}
            <Button type="submit" disabled={start.isPending || !endpoint.trim() || !s3Url.trim()}>
              <Database size={15} /> {start.isPending ? nl ? "Bezig…" : "Starting…" : nl ? "Importeer uit S3" : "Import from S3"}
            </Button>
          </form>
        </CardContent>
      </Card>
    </div>
  );
}

function HfImportForm({ onStarted, initialUrl = "" }: { onStarted: () => void; initialUrl?: string }) {
  const nl = useI18n().locale === "nl";
  const [url, setUrl] = useState(initialUrl);
  const [token, setToken] = useState("");
  const [namespace, setNamespace] = useState("");
  const [name, setName] = useState("");
  const [repoType, setRepoType] = useState<"model" | "dataset">("model");
  const [visibility, setVisibility] = useState("public");
  const [description, setDescription] = useState("");
  const [license, setLicense] = useState("");
  const [task, setTask] = useState("");
  const [library, setLibrary] = useState("");
  const [tags, setTags] = useState("");
  const [preview, setPreview] = useState<HfPreview | null>(null);
  const [startedId, setStartedId] = useState<string | null>(null);

  function dest(): HfImportInput {
    return {
      url: url.trim(),
      hf_token: token || undefined,
      repo_type: repoType,
      namespace: namespace.trim() || undefined,
      name: name.trim() || undefined,
      visibility,
      description: description.trim() || undefined,
      license: license.trim() || undefined,
      task: task.trim() || undefined,
      library: library.trim() || undefined,
      tags: tags
        .split(",")
        .map((t) => t.trim())
        .filter(Boolean),
    };
  }
  function applyPreview(p: HfPreview) {
    setPreview(p);
    setRepoType(p.repo_type);
    setNamespace(p.suggestions.namespace);
    setName(p.suggestions.name);
    if (!description) setDescription(p.description || "");
    if (!license) setLicense(p.license || "");
    if (!task) setTask(p.task || "");
    if (!library) setLibrary(p.library || "");
    if (!tags) setTags((p.tags ?? []).join(", "));
  }
  const inspect = useMutation({
    mutationFn: () => hub.imports.hfPreview({ url: url.trim(), hf_token: token || undefined, revision: undefined }),
    onSuccess: applyPreview,
  });
  const start = useMutation({
    mutationFn: () => hub.imports.startHf(dest()),
    onSuccess: (job) => {
      setStartedId(job.id);
      setToken("");
      onStarted();
    },
  });
  function submitInspect(e: FormEvent) {
    e.preventDefault();
    if (inspect.isPending) return;
    start.reset();
    inspect.mutate();
  }
  function submitStart(e: FormEvent) {
    e.preventDefault();
    if (start.isPending) return;
    start.mutate();
  }
  return (
    <div className="grid gap-5 lg:grid-cols-[1.15fr_0.85fr]">
      <Card>
        <CardContent className="pt-5 flex flex-col gap-4">
          <form onSubmit={submitInspect} className="flex flex-col gap-4">
            <Field>
              <FieldLabel htmlFor="hf-url">Hugging Face URL</FieldLabel>
              <Input
                id="hf-url"
                value={url}
                onChange={(e) => setUrl(e.target.value)}
                placeholder="https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214"
              />
              <p className="text-xs text-muted-foreground mt-1">
                {nl
                  ? "Plak een model- of dataset-URL of een repo-id (org/naam). De viewer haalt metadata en bestanden op."
                  : "Paste a model or dataset URL or a repo id (org/name). The viewer fetches metadata and files."}
              </p>
            </Field>
            <Field>
              <FieldLabel htmlFor="hf-token">HF token ({nl ? "optioneel" : "optional"})</FieldLabel>
              <Input
                id="hf-token"
                type="password"
                autoComplete="new-password"
                value={token}
                onChange={(e) => setToken(e.target.value)}
                placeholder={nl ? "voor private of gated repos (leeg = HF_TOKEN env)" : "for private or gated repos (empty = HF_TOKEN env)"}
              />
            </Field>
            <div>
              <Button type="submit" variant="outline" disabled={inspect.isPending || !url.trim()}>
                <ArrowUpRight size={15} /> {inspect.isPending ? nl ? "Ophalen…" : "Loading…" : nl ? "Viewer laden" : "Inspect URL"}
              </Button>
            </div>
          </form>
          {inspect.error ? (
            <Alert variant="destructive" role="alert">
              <AlertTitle>{nl ? "Hugging Face-inspectie mislukt" : "Hugging Face inspection failed"}</AlertTitle>
              <AlertDescription>{inspect.error.message}</AlertDescription>
            </Alert>
          ) : null}
          {preview ? (
            <div className="rounded-lg border p-4 flex flex-col gap-3">
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div>
                  <div className="flex flex-wrap items-center gap-2">
                    <Badge variant="secondary">{preview.repo_type === "dataset" ? "Dataset" : "Model"}</Badge>
                    <span className="font-mono font-semibold text-sm">{preview.repo_id}</span>
                    {preview.private ? <Badge variant="outline">private</Badge> : null}
                    {preview.gated ? <Badge variant="warning">gated</Badge> : null}
                  </div>
                  <p className="mt-1 text-sm text-muted-foreground">
                    {preview.description || (nl ? "Geen omschrijving." : "No description.")}
                  </p>
                </div>
                <Button asChild size="xs" variant="outline">
                  <a href={preview.source_url} target="_blank" rel="noreferrer">
                    <ExternalLink size={13} /> Hugging Face
                  </a>
                </Button>
              </div>
              <div className="flex flex-wrap gap-4 text-xs text-muted-foreground">
                <span>
                  revision <code>{preview.revision}</code>
                </span>
                {preview.sha ? (
                  <span>
                    sha <code>{preview.sha.slice(0, 12)}</code>
                  </span>
                ) : null}
                <span>
                  <strong className="text-foreground">{preview.total_files}</strong> {nl ? "bestanden" : "files"}
                </span>
                <span>
                  <strong className="text-foreground">{fmtBytes(preview.total_bytes)}</strong>
                </span>
                {preview.license ? <Badge variant="outline">{preview.license}</Badge> : null}
                {preview.task ? <Badge variant="outline">{preview.task}</Badge> : null}
                {preview.library ? <Badge variant="secondary">{preview.library}</Badge> : null}
              </div>
              {(preview.tags ?? []).length ? (
                <div className="flex flex-wrap gap-1.5">
                  {(preview.tags ?? []).map((t) => (
                    <Badge key={t} variant="ghost">
                      #{t}
                    </Badge>
                  ))}
                </div>
              ) : null}
              <FilePreviewTable files={preview.files} truncated={preview.truncated} total={preview.total_files} />
            </div>
          ) : (
            <div className="rounded-lg border border-dashed p-8 text-center text-sm text-muted-foreground">
              <CloudDownload className="mx-auto mb-2" size={24} />
              {nl
                ? "Voer een Hugging Face URL in en klik op Viewer laden om metadata en bestanden te bekijken."
                : "Enter a Hugging Face URL and click Inspect URL to view metadata and files."}
            </div>
          )}
        </CardContent>
      </Card>
      <Card>
        <CardContent className="pt-5">
          <form onSubmit={submitStart} className="flex flex-col gap-4">
            <DestinationFields
              namespace={namespace}
              setName={setNamespace}
              name={name}
              setRepoName={setName}
              repoType={repoType}
              setRepoType={setRepoType}
              visibility={visibility}
              setVisibility={setVisibility}
              description={description}
              setDescription={setDescription}
              license={license}
              setLicense={setLicense}
              task={task}
              setTask={setTask}
              library={library}
              setLibrary={setLibrary}
              tags={tags}
              setTags={setTags}
              lockType
            />
            {start.error ? (
              <Alert variant="destructive" role="alert">
                <AlertTitle>{nl ? "Import starten mislukt" : "Could not start import"}</AlertTitle>
                <AlertDescription>{start.error.message}</AlertDescription>
              </Alert>
            ) : null}
            {startedId ? (
              <Alert>
                <AlertDescription>
                  {nl ? "Importtaak gestart: " : "Import job started: "}
                  <code>{startedId}</code>
                </AlertDescription>
              </Alert>
            ) : null}
            <Button type="submit" disabled={start.isPending || !url.trim()}>
              <CloudDownload size={15} /> {start.isPending ? nl ? "Bezig…" : "Starting…" : nl ? "Download naar Arsenal" : "Download into Arsenal"}
            </Button>
            <p className="text-xs text-muted-foreground">
              {nl
                ? "De import streamt bestanden naar de blob store, verifieert SHA-256 en maakt een model-/datasetsnapshot."
                : "The import streams files into the blob store, verifies SHA-256 and creates a model/dataset snapshot."}
            </p>
          </form>
        </CardContent>
      </Card>
    </div>
  );
}

export function ImportPage() {
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const [searchParams] = useSearchParams();
  const initialUrl = searchParams.get("url") ?? "";
  const [tab, setTab] = useState<"s3" | "hf">(initialUrl ? "hf" : "s3");
  const jobs = useQuery({ queryKey: ["hub-imports"], queryFn: () => hub.imports.list() });
  const onStarted = () => void client.invalidateQueries({ queryKey: ["hub-imports"] });
  return (
    <section className="flex flex-col gap-5">
      <PageHeading
        icon={<CloudDownload />}
        title={nl ? "Import" : "Import"}
        description={
          nl
            ? "Importeer modellen en datasets vanuit S3 (Ceph RGW) of direct via een Hugging Face URL."
            : "Import models and datasets from S3 (Ceph RGW) or directly from a Hugging Face URL."
        }
        actions={
          <Button variant="outline" size="sm" onClick={() => void jobs.refetch()} disabled={jobs.isFetching}>
            <RefreshCw size={15} className={jobs.isFetching ? "animate-spin" : ""} />
            {nl ? "Taken vernieuwen" : "Refresh jobs"}
          </Button>
        }
      />
      <Tabs value={tab} onValueChange={(v) => setTab(v as "s3" | "hf")}>
        <TabsList>
          <TabsTrigger value="s3">
            <Database size={14} className="mr-1.5" /> S3 / Ceph RGW
          </TabsTrigger>
          <TabsTrigger value="hf">
            <CloudDownload size={14} className="mr-1.5" /> Hugging Face
          </TabsTrigger>
        </TabsList>
      </Tabs>
      {tab === "s3" ? <S3ImportForm onStarted={onStarted} /> : <HfImportForm onStarted={onStarted} initialUrl={initialUrl} />}
      <ImportJobs />
      <div className="flex items-center gap-2 text-xs text-muted-foreground">
        <Boxes size={13} />
        {nl
          ? "Grote bestanden (safetensors, gguf, parquet, >10 MiB) worden als LFS-object opgeslagen; kleine bestanden als git-blobs."
          : "Large files (safetensors, gguf, parquet, >10 MiB) are stored as LFS objects; small files as git blobs."}
      </div>
    </section>
  );
}
