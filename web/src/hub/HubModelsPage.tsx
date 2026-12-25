import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Boxes, Cpu, Download, Globe, Heart, Lock, Plus, RefreshCw, Search } from "lucide-react";
import { useMemo, useState, type FormEvent } from "react";
import { Link, useNavigate } from "react-router";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent } from "@indentia/ui/primitives/card";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Tabs, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { Textarea } from "@indentia/ui/primitives/textarea";
import { queries } from "../api";
import { hub, type HubRepo } from "../api/hub";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { fmtDate, fmtNumber, GatedBadge, VisibilityBadge } from "./shared";

const gradients = [
  "from-sky-500/15 to-indigo-500/10 text-sky-600 dark:text-sky-300",
  "from-emerald-500/15 to-teal-500/10 text-emerald-600 dark:text-emerald-300",
  "from-violet-500/15 to-fuchsia-500/10 text-violet-600 dark:text-violet-300",
  "from-amber-500/15 to-orange-500/10 text-amber-600 dark:text-amber-300",
];
const gradientFor = (id: string) => gradients[[...id].reduce((a, c) => a + c.charCodeAt(0), 0) % gradients.length];

export function RepoCard({ repo, kind }: { repo: HubRepo; kind: "model" | "dataset" }) {
  const base = kind === "model" ? "/models" : "/datasets";
  return (
    <Link
      to={`${base}/${encodeURIComponent(repo.namespace)}/${encodeURIComponent(repo.name)}`}
      className="group block rounded-xl border bg-card p-4 transition hover:border-primary/50 hover:shadow-md focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
    >
      <div className="flex items-start gap-3">
        <div className={`flex h-10 w-10 shrink-0 items-center justify-center rounded-lg bg-gradient-to-br ${gradientFor(repo.path)}`}>
          {kind === "model" ? <Cpu size={20} /> : <Boxes size={20} />}
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex items-start justify-between gap-2">
            <h3 className="font-semibold truncate group-hover:text-primary">{repo.path}</h3>
            <div className="flex items-center gap-1 shrink-0">
              <VisibilityBadge visibility={repo.visibility} />
              <GatedBadge gated={repo.gated} />
            </div>
          </div>
          <p className="mt-1 text-sm text-muted-foreground line-clamp-2 min-h-10">
            {repo.description || (kind === "model" ? "No description yet." : "No description yet.")}
          </p>
          <div className="mt-2 flex flex-wrap items-center gap-1.5">
            {repo.library ? <Badge variant="secondary">{repo.library}</Badge> : null}
            {repo.task ? <Badge variant="outline">{repo.task}</Badge> : null}
            {repo.license ? <Badge variant="outline">{repo.license}</Badge> : null}
            {repo.tags.slice(0, 3).map((t) => (
              <Badge key={t} variant="ghost">
                #{t}
              </Badge>
            ))}
          </div>
          <div className="mt-3 flex items-center gap-4 text-xs text-muted-foreground">
            <span className="inline-flex items-center gap-1">
              <Download size={13} /> {fmtNumber(repo.downloads ?? 0)}
            </span>
            <span className="inline-flex items-center gap-1">
              <Heart size={13} /> {fmtNumber(repo.likes ?? 0)}
            </span>
            <span className="ml-auto">Updated {fmtDate(repo.updated)}</span>
          </div>
        </div>
      </div>
    </Link>
  );
}

export function CreateRepoDialog({
  open,
  onOpenChange,
  kind,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  kind: "model" | "dataset";
}) {
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const navigate = useNavigate();
  const me = useQuery(queries.me());
  const [namespace, setNamespace] = useState("");
  const [name, setName] = useState("");
  const effectiveNamespace = namespace || me.data?.username || "";
  const [visibility, setVisibility] = useState("public");
  const [description, setDescription] = useState("");
  const [license, setLicense] = useState("");
  const [task, setTask] = useState("");
  const [library, setLibrary] = useState("");
  const [tags, setTags] = useState("");
  const [gated, setGated] = useState("none");
  const create = useMutation({
    mutationFn: () =>
      hub.repos.create({
        type: kind,
        namespace: effectiveNamespace.trim(),
        name: name.trim(),
        visibility,
        description,
        license: license.trim() || null,
        task: task.trim() || null,
        library: library.trim() || null,
        tags: tags
          .split(",")
          .map((t) => t.trim())
          .filter(Boolean),
        gated: gated === "none" ? null : { mode: gated },
      }),
    onSuccess: (repo) => {
      void client.invalidateQueries({ queryKey: ["hub-repos"] });
      onOpenChange(false);
      navigate(`/${kind === "model" ? "models" : "datasets"}/${encodeURIComponent(repo.namespace)}/${encodeURIComponent(repo.name)}`);
    },
  });
  const valid = /^[a-zA-Z0-9][a-zA-Z0-9_.-]*$/.test(effectiveNamespace.trim()) && /^[a-zA-Z0-9][a-zA-Z0-9_.-]*$/.test(name.trim());
  function submit(e: FormEvent) {
    e.preventDefault();
    if (!valid || create.isPending) return;
    create.mutate();
  }
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-2xl max-h-[85vh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>{nl ? (kind === "model" ? "Nieuw model" : "Nieuwe dataset") : kind === "model" ? "New model" : "New dataset"}</DialogTitle>
          <DialogDescription>
            {nl
              ? "Maak een repository in de Hub. Inhalen kan via Git, de Hub API, Xet of de web-uploader."
              : "Create a Hub repository. Push content with Git, the Hub API, Xet or the CLI."}
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={submit} className="grid gap-4">
          <div className="grid gap-4 sm:grid-cols-2">
            <Field>
              <FieldLabel htmlFor="repo-ns">Namespace</FieldLabel>
              <Input
                id="repo-ns"
                required
                value={effectiveNamespace}
                onChange={(e) => setNamespace(e.target.value)}
                placeholder={nl ? "je namespace" : "your namespace"}
              />
            </Field>
            <Field>
              <FieldLabel htmlFor="repo-name">{nl ? "Naam" : "Name"}</FieldLabel>
              <Input id="repo-name" required value={name} onChange={(e) => setName(e.target.value)} placeholder={kind === "model" ? "tiny-llm" : "demo-dataset"} />
            </Field>
          </div>
          <div className="grid gap-4 sm:grid-cols-3">
            <Field>
              <FieldLabel htmlFor="repo-vis">{nl ? "Zichtbaarheid" : "Visibility"}</FieldLabel>
              <NativeSelect id="repo-vis" value={visibility} onChange={(e) => setVisibility(e.target.value)}>
                <NativeSelectOption value="public">Public</NativeSelectOption>
                <NativeSelectOption value="internal">Internal</NativeSelectOption>
                <NativeSelectOption value="private">Private</NativeSelectOption>
              </NativeSelect>
            </Field>
            <Field>
              <FieldLabel htmlFor="repo-gated">{nl ? "Toegang" : "Gated access"}</FieldLabel>
              <NativeSelect id="repo-gated" value={gated} onChange={(e) => setGated(e.target.value)}>
                <NativeSelectOption value="none">{nl ? "Open" : "Open"}</NativeSelectOption>
                <NativeSelectOption value="manual">{nl ? "Handmatig goedkeuren" : "Manual approval"}</NativeSelectOption>
                <NativeSelectOption value="automatic">{nl ? "Automatisch" : "Automatic"}</NativeSelectOption>
              </NativeSelect>
            </Field>
            <Field>
              <FieldLabel htmlFor="repo-license">License</FieldLabel>
              <Input id="repo-license" value={license} onChange={(e) => setLicense(e.target.value)} placeholder="apache-2.0" />
            </Field>
          </div>
          {kind === "model" ? (
            <div className="grid gap-4 sm:grid-cols-2">
              <Field>
                <FieldLabel htmlFor="repo-task">Pipeline tag</FieldLabel>
                <Input id="repo-task" value={task} onChange={(e) => setTask(e.target.value)} placeholder="text-generation" />
              </Field>
              <Field>
                <FieldLabel htmlFor="repo-library">Library</FieldLabel>
                <Input id="repo-library" value={library} onChange={(e) => setLibrary(e.target.value)} placeholder="transformers" />
              </Field>
            </div>
          ) : null}
          <Field>
            <FieldLabel htmlFor="repo-desc">{nl ? "Omschrijving" : "Description"}</FieldLabel>
            <Textarea id="repo-desc" value={description} onChange={(e) => setDescription(e.target.value)} rows={3} />
          </Field>
          <Field>
            <FieldLabel htmlFor="repo-tags">Tags</FieldLabel>
            <Input id="repo-tags" value={tags} onChange={(e) => setTags(e.target.value)} placeholder="llama, chat, gguf" />
          </Field>
          {create.error ? (
            <Alert variant="destructive" role="alert">
              <AlertTitle>{nl ? "Aanmaken mislukt" : "Create failed"}</AlertTitle>
              <AlertDescription>{create.error.message}</AlertDescription>
            </Alert>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
              {nl ? "Annuleren" : "Cancel"}
            </Button>
            <Button type="submit" disabled={!valid || create.isPending}>
              {nl ? "Repository aanmaken" : "Create repository"}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function HubModelsPage() {
  const { locale } = useI18n();
  const nl = locale === "nl";
  const [search, setSearch] = useState("");
  const [vis, setVis] = useState("all");
  const [createOpen, setCreateOpen] = useState(false);
  const repos = useQuery({ queryKey: ["hub-repos", "model"], queryFn: () => hub.repos.list({ type: "model" }) });
  const published = useQuery({ queryKey: ["hub-models-published"], queryFn: hub.models.list, retry: false });
  const allModels = useMemo(() => {
    const byPath = new Map<string, HubRepo>();
    for (const r of repos.data?.items ?? []) byPath.set(r.path, r);
    for (const m of published.data ?? []) {
      const id = m.id || m.modelId || "";
      if (!id || byPath.has(id)) continue;
      const [ns, ...rest] = id.split("/");
      const name = rest.join("/");
      if (!ns || !name) continue;
      byPath.set(id, {
        id,
        path: id,
        type: "model",
        namespace: ns,
        name,
        visibility: m.private ? "private" : "public",
        owner: m.author ?? ns,
        description: "",
        license: m.cardData?.license ?? null,
        task: m.pipeline_tag ?? null,
        library: m.library_name ?? null,
        tags: m.tags ?? [],
        gated: m.gated ? { mode: typeof m.gated === "string" ? m.gated : "manual" } : null,
        mirror: false,
        downloads: m.downloads ?? 0,
        likes: m.likes ?? 0,
        created: m.lastModified ?? new Date().toISOString(),
        updated: m.lastModified ?? new Date().toISOString(),
      });
    }
    return [...byPath.values()];
  }, [repos.data, published.data]);
  const items = useMemo(() => {
    const needle = search.trim().toLowerCase();
    return allModels
      .filter((r) => vis === "all" || r.visibility === vis)
      .filter((r) =>
        !needle
          ? true
          : `${r.path} ${r.description} ${r.tags.join(" ")} ${r.task ?? ""} ${r.library ?? ""}`.toLowerCase().includes(needle),
      )
      .sort((a, b) => (b.updated ?? "").localeCompare(a.updated ?? ""));
  }, [allModels, search, vis]);
  const counts = useMemo(
    () => ({
      all: allModels.length,
      public: allModels.filter((r) => r.visibility === "public").length,
      internal: allModels.filter((r) => r.visibility === "internal").length,
      private: allModels.filter((r) => r.visibility === "private").length,
    }),
    [allModels],
  );
  return (
    <section className="flex flex-col gap-5">
      <PageHeading
        icon={<Cpu />}
        title={nl ? "Modellen" : "Models"}
        description={
          nl
            ? "Hugging Face-compatibele modelrepositories met metadata, kwantisaties, viewers en toegangscontrole."
            : "Hugging Face compatible model repositories with metadata, quantizations, viewers and access control."
        }
        actions={
          <>
            <Button variant="outline" size="sm" onClick={() => void repos.refetch()} disabled={repos.isFetching}>
              <RefreshCw size={15} />
            </Button>
            <Button size="sm" onClick={() => setCreateOpen(true)}>
              <Plus size={15} /> {nl ? "Nieuw model" : "New model"}
            </Button>
          </>
        }
      />
      <div className="flex flex-wrap items-center gap-3">
        <div className="relative flex-1 min-w-64">
          <Search size={16} className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground" />
          <Input
            aria-label={nl ? "Modellen zoeken" : "Search models"}
            className="pl-9"
            placeholder={nl ? "Zoek op naam, taak, tag of beschrijving…" : "Search by name, task, tag or description…"}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </div>
        <Tabs value={vis} onValueChange={setVis}>
          <TabsList>
            <TabsTrigger value="all">
              {nl ? "Alle" : "All"} <span className="ml-1 text-xs opacity-70">{counts.all}</span>
            </TabsTrigger>
            <TabsTrigger value="public">
              <Globe size={13} className="mr-1" /> {counts.public}
            </TabsTrigger>
            <TabsTrigger value="internal">{counts.internal}</TabsTrigger>
            <TabsTrigger value="private">
              <Lock size={13} className="mr-1" /> {counts.private}
            </TabsTrigger>
          </TabsList>
        </Tabs>
      </div>
      {repos.isError ? (
        <ErrorState error={repos.error} onRetry={() => void repos.refetch()} />
      ) : repos.isPending ? (
        <Loading />
      ) : items.length === 0 ? (
        <Card>
          <CardContent className="flex flex-col items-center gap-3 py-14 text-center">
            <div className="flex h-12 w-12 items-center justify-center rounded-xl bg-muted">
              <Cpu size={22} />
            </div>
            <div>
              <p className="font-medium">{nl ? "Nog geen modellen" : "No models yet"}</p>
              <p className="text-sm text-muted-foreground">
                {nl ? "Maak een repository en push met de Hub API of Git." : "Create a repository and push with the Hub API or Git."}
              </p>
            </div>
            <Button onClick={() => setCreateOpen(true)}>
              <Plus size={15} /> {nl ? "Nieuw model" : "New model"}
            </Button>
          </CardContent>
        </Card>
      ) : (
        <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
          {items.map((repo) => (
            <RepoCard key={`${repo.namespace}/${repo.name}`} repo={repo} kind="model" />
          ))}
        </div>
      )}
      <CreateRepoDialog open={createOpen} onOpenChange={setCreateOpen} kind="model" />
    </section>
  );
}
