import { useQuery } from "@tanstack/react-query";
import { ArrowUpRight, Compass, Database, Download, ExternalLink, Heart, RefreshCw, Search } from "lucide-react";
import { useMemo, useState, type FormEvent } from "react";
import { Link } from "react-router";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Tabs, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { hub, type DiscoverDetail, type DiscoverItem } from "../api/hub";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { fmtDate, fmtNumber, MetadataRow, Panel } from "./shared";

function itemId(item: DiscoverItem) {
  return String(item.id ?? item.modelId ?? "");
}

function AuthorAndTags({ item }: { item: DiscoverItem }) {
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      {item.pipeline_tag ? <Badge variant="outline">{String(item.pipeline_tag)}</Badge> : null}
      {(item.tags ?? []).slice(0, 4).map((t) => (
        <Badge key={t} variant="ghost">
          #{t}
        </Badge>
      ))}
    </div>
  );
}

export function DiscoverPage() {
  const nl = useI18n().locale === "nl";
  const [kind, setKind] = useState<"models" | "datasets">("models");
  const [input, setInput] = useState("");
  const [search, setSearch] = useState("");
  const [sort, setSort] = useState("downloads");
  const [selected, setSelected] = useState<{ kind: "models" | "datasets"; ns: string; name: string } | null>(null);
  const upstreams = useQuery({ queryKey: ["hub-upstreams"], queryFn: hub.discover.upstreams, retry: false });
  const query = { search: search || undefined, sort, limit: 24 };
  const models = useQuery({
    queryKey: ["hub-discover-models", search, sort],
    queryFn: () => hub.discover.models(query),
    enabled: kind === "models",
    retry: false,
  });
  const datasets = useQuery({
    queryKey: ["hub-discover-datasets", search, sort],
    queryFn: () => hub.discover.datasets(query),
    enabled: kind === "datasets",
    retry: false,
  });
  const active = kind === "models" ? models : datasets;
  const detail = useQuery({
    queryKey: ["hub-discover-detail", selected?.kind, selected?.ns, selected?.name],
    queryFn: () =>
      selected!.kind === "models"
        ? hub.discover.model(selected!.ns, selected!.name)
        : hub.discover.dataset(selected!.ns, selected!.name),
    enabled: !!selected,
    retry: false,
  });
  const items = useMemo(() => active.data?.items ?? [], [active.data]);
  function submit(e: FormEvent) {
    e.preventDefault();
    setSearch(input.trim());
  }
  const upstream = upstreams.data?.[0];
  return (
    <section className="flex flex-col gap-5">
      <PageHeading
        icon={<Compass />}
        title={nl ? "Discover" : "Discover"}
        description={
          nl
            ? "Verken modellen en datasets van upstreams zoals Hugging Face en zie wat al in Arsenal staat."
            : "Explore models and datasets from upstreams such as Hugging Face and see what is already in Arsenal."
        }
        actions={
          <Button variant="outline" size="sm" onClick={() => void active.refetch()} disabled={active.isFetching}>
            <RefreshCw size={15} className={active.isFetching ? "animate-spin" : ""} />
          </Button>
        }
      />
      {upstream ? (
        <div className="flex flex-wrap items-center gap-2 text-sm text-muted-foreground">
          <Badge variant="secondary">{upstream.name}</Badge>
          <code className="text-xs">{upstream.endpoint}</code>
        </div>
      ) : null}
      <div className="flex flex-wrap items-center gap-3">
        <form onSubmit={submit} className="flex flex-1 min-w-64 items-center gap-2">
          <div className="relative flex-1">
            <Search size={16} className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground" />
            <Input
              aria-label={nl ? "Upstream doorzoeken" : "Search upstream"}
              className="pl-9"
              placeholder={nl ? "Zoek modellen of datasets upstream…" : "Search upstream models or datasets…"}
              value={input}
              onChange={(e) => setInput(e.target.value)}
            />
          </div>
          <Button type="submit" variant="outline">
            {nl ? "Zoeken" : "Search"}
          </Button>
        </form>
        <Tabs value={kind} onValueChange={(v) => setKind(v as typeof kind)}>
          <TabsList>
            <TabsTrigger value="models">Models</TabsTrigger>
            <TabsTrigger value="datasets">Datasets</TabsTrigger>
          </TabsList>
        </Tabs>
        <NativeSelect aria-label="Sort" value={sort} onChange={(e) => setSort(e.target.value)} className="w-40">
          <NativeSelectOption value="downloads">{nl ? "Downloads" : "Downloads"}</NativeSelectOption>
          <NativeSelectOption value="likes">{nl ? "Likes" : "Likes"}</NativeSelectOption>
          <NativeSelectOption value="lastModified">{nl ? "Laatst gewijzigd" : "Last modified"}</NativeSelectOption>
          <NativeSelectOption value="trendingScore">{nl ? "Trending" : "Trending"}</NativeSelectOption>
        </NativeSelect>
      </div>
      {active.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>
            {nl
              ? `Upstream niet bereikbaar: ${active.error.message}`
              : `Upstream unavailable: ${active.error.message}`}
          </AlertDescription>
        </Alert>
      ) : active.isPending ? (
        <Loading />
      ) : items.length === 0 ? (
        <Panel title={nl ? "Geen resultaten" : "No results"}>
          <p className="text-sm text-muted-foreground">
            {nl ? "Pas je zoekopdracht aan of kies een andere upstream." : "Adjust your search or pick another upstream."}
          </p>
        </Panel>
      ) : (
        <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
          {items.map((item) => {
            const id = itemId(item);
            const [ns, name] = id.split("/");
            if (!ns || !name) return null;
            return (
              <button
                key={id}
                type="button"
                onClick={() => setSelected({ kind, ns, name })}
                className="text-left rounded-xl border bg-card p-4 transition hover:border-primary/50 hover:shadow-md"
              >
                <div className="flex items-start justify-between gap-2">
                  <div className="flex items-center gap-2 min-w-0">
                    {kind === "models" ? <span className="text-sky-600 dark:text-sky-300">●</span> : <Database size={16} />}
                    <h3 className="font-semibold truncate">{id}</h3>
                  </div>
                  {item.in_arsenal ? (
                    <Badge variant="success">In Arsenal</Badge>
                  ) : item.partially_in_arsenal ? (
                    <Badge variant="warning">Partial</Badge>
                  ) : (
                    <Badge variant="outline">{nl ? "Niet aanwezig" : "Not in Arsenal"}</Badge>
                  )}
                </div>
                <div className="mt-2 flex items-center gap-3 text-xs text-muted-foreground">
                  <span className="inline-flex items-center gap-1">
                    <Download size={12} /> {fmtNumber(item.downloads ?? 0)}
                  </span>
                  <span className="inline-flex items-center gap-1">
                    <Heart size={12} /> {fmtNumber(item.likes ?? 0)}
                  </span>
                  <span className="ml-auto">{fmtDate(item.lastModified)}</span>
                </div>
                <div className="mt-2">
                  <AuthorAndTags item={item} />
                </div>
              </button>
            );
          })}
        </div>
      )}

      <Dialog open={!!selected} onOpenChange={(open) => !open && setSelected(null)}>
        <DialogContent className="max-w-2xl max-h-[85vh] overflow-y-auto">
          <DialogHeader>
            <DialogTitle className="break-all">
              {selected?.kind === "models" ? "Model" : "Dataset"}: {selected?.ns}/{selected?.name}
            </DialogTitle>
            <DialogDescription>
              {detail.data?.in_arsenal ? (
                <Badge variant="success">In Arsenal</Badge>
              ) : (
                <Badge variant="outline">{nl ? "Niet in Arsenal" : "Not in Arsenal"}</Badge>
              )}
            </DialogDescription>
          </DialogHeader>
          {detail.isPending ? (
            <Loading />
          ) : detail.isError ? (
            <ErrorState error={detail.error} onRetry={() => void detail.refetch()} />
          ) : (
            <DiscoverDetailView detail={detail.data} kind={selected?.kind ?? "models"} ns={selected?.ns ?? ""} name={selected?.name ?? ""} />
          )}
          <div className="flex justify-end gap-2">
            {detail.data?.in_arsenal ? (
              <Button asChild size="sm">
                <Link to={`/${selected?.kind === "models" ? "models" : "datasets"}/${encodeURIComponent(selected?.ns ?? "")}/${encodeURIComponent(selected?.name ?? "")}`}>
                  <ExternalLink size={14} /> {nl ? "Openen in Arsenal" : "Open in Arsenal"}
                </Link>
              </Button>
            ) : (
              <>
                <span className="text-xs text-muted-foreground flex items-center gap-1">
                  <ArrowUpRight size={13} />
                  {nl ? "Nog niet in Arsenal." : "Not in Arsenal yet."}
                </span>
                <Button asChild size="sm">
                  <Link
                    to={`/import?url=${encodeURIComponent(
                      detail.data?.source_url ??
                        `https://huggingface.co/${selected?.kind === "datasets" ? "datasets/" : ""}${selected?.ns ?? ""}/${selected?.name ?? ""}`,
                    )}`}
                  >
                    <ArrowUpRight size={14} /> {nl ? "Importeren in Arsenal" : "Import into Arsenal"}
                  </Link>
                </Button>
              </>
            )}
          </div>
        </DialogContent>
      </Dialog>
    </section>
  );
}

function DiscoverDetailView({ detail, kind, ns, name }: { detail: DiscoverDetail; kind: "models" | "datasets"; ns: string; name: string }) {
  const nl = useI18n().locale === "nl";
  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col">
        <MetadataRow label={nl ? "Auteurs" : "Author"}>{detail.author ?? ns}</MetadataRow>
        <MetadataRow label={nl ? "Downloads" : "Downloads"}>{fmtNumber(detail.downloads ?? 0)}</MetadataRow>
        <MetadataRow label="Likes">{fmtNumber(detail.likes ?? 0)}</MetadataRow>
        <MetadataRow label={nl ? "Laatst gewijzigd" : "Last modified"}>{fmtDate(detail.lastModified)}</MetadataRow>
        <MetadataRow label={nl ? "Gated" : "Gated"}>{detail.gated ? "yes" : "no"}</MetadataRow>
        <MetadataRow label="Arsenal">{String(detail.arsenal_state ?? (detail.in_arsenal ? "in_arsenal" : "not_in_arsenal"))}</MetadataRow>
      </div>
      {detail.siblings?.length ? (
        <div className="rounded-lg border overflow-auto max-h-64">
          <div className="p-2 text-xs text-muted-foreground border-b">
            {detail.siblings.length} {nl ? "bestanden upstream" : "upstream files"}
          </div>
          <div className="p-2 font-mono text-xs flex flex-col gap-1">
            {detail.siblings.slice(0, 100).map((f) => (
              <div key={f.rfilename} className="flex justify-between gap-3">
                <span className="truncate">{f.rfilename}</span>
                <span className="text-muted-foreground shrink-0">{f.size ?? ""}</span>
              </div>
            ))}
          </div>
        </div>
      ) : null}
      <div className="text-xs text-muted-foreground">
        <code>
          HF_ENDPOINT=… hf download {ns}/{name}
          {kind === "datasets" ? " --repo-type dataset" : ""}
        </code>
      </div>
    </div>
  );
}
