import { useQuery } from "@tanstack/react-query";
import { Boxes, Database, Plus, RefreshCw, Search } from "lucide-react";
import { useMemo, useState } from "react";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent } from "@indentia/ui/primitives/card";
import { Input } from "@indentia/ui/primitives/input";
import { Tabs, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { hub } from "../api/hub";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { CreateRepoDialog, RepoCard } from "./HubModelsPage";

export function HubDatasetsPage() {
  const { locale } = useI18n();
  const nl = locale === "nl";
  const [search, setSearch] = useState("");
  const [vis, setVis] = useState("all");
  const [createOpen, setCreateOpen] = useState(false);
  const repos = useQuery({ queryKey: ["hub-repos", "dataset"], queryFn: () => hub.repos.list({ type: "dataset" }) });
  const items = useMemo(() => {
    const needle = search.trim().toLowerCase();
    return (repos.data?.items ?? [])
      .filter((r) => vis === "all" || r.visibility === vis)
      .filter((r) => !needle || `${r.path} ${r.description} ${r.tags.join(" ")} ${r.license ?? ""}`.toLowerCase().includes(needle))
      .sort((a, b) => (b.updated ?? "").localeCompare(a.updated ?? ""));
  }, [repos.data, search, vis]);
  const counts = useMemo(() => {
    const all = repos.data?.items ?? [];
    return {
      all: all.length,
      public: all.filter((r) => r.visibility === "public").length,
      internal: all.filter((r) => r.visibility === "internal").length,
      private: all.filter((r) => r.visibility === "private").length,
    };
  }, [repos.data]);
  return (
    <section className="flex flex-col gap-5">
      <PageHeading
        icon={<Database />}
        title={nl ? "Datasets" : "Datasets"}
        description={
          nl
            ? "Datasets met viewer, splits, statistieken, Parquet/Croissant-metadata en Hub API."
            : "Datasets with a built-in viewer, splits, statistics, Parquet/Croissant metadata and the Hub API."
        }
        actions={
          <>
            <Button variant="outline" size="sm" onClick={() => void repos.refetch()} disabled={repos.isFetching}>
              <RefreshCw size={15} />
            </Button>
            <Button size="sm" onClick={() => setCreateOpen(true)}>
              <Plus size={15} /> {nl ? "Nieuwe dataset" : "New dataset"}
            </Button>
          </>
        }
      />
      <div className="flex flex-wrap items-center gap-3">
        <div className="relative flex-1 min-w-64">
          <Search size={16} className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground" />
          <Input
            aria-label={nl ? "Datasets zoeken" : "Search datasets"}
            className="pl-9"
            placeholder={nl ? "Zoek datasets…" : "Search datasets…"}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </div>
        <Tabs value={vis} onValueChange={setVis}>
          <TabsList>
            <TabsTrigger value="all">
              {nl ? "Alle" : "All"} <span className="ml-1 text-xs opacity-70">{counts.all}</span>
            </TabsTrigger>
            <TabsTrigger value="public">{counts.public}</TabsTrigger>
            <TabsTrigger value="internal">{counts.internal}</TabsTrigger>
            <TabsTrigger value="private">{counts.private}</TabsTrigger>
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
              <Boxes size={22} />
            </div>
            <div>
              <p className="font-medium">{nl ? "Nog geen datasets" : "No datasets yet"}</p>
              <p className="text-sm text-muted-foreground">
                {nl ? "Maak een dataset en upload CSV, JSONL of Parquet." : "Create a dataset and upload CSV, JSONL or Parquet."}
              </p>
            </div>
            <Button onClick={() => setCreateOpen(true)}>
              <Plus size={15} /> {nl ? "Nieuwe dataset" : "New dataset"}
            </Button>
          </CardContent>
        </Card>
      ) : (
        <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
          {items.map((repo) => (
            <RepoCard key={`${repo.namespace}/${repo.name}`} repo={repo} kind="dataset" />
          ))}
        </div>
      )}
      <CreateRepoDialog open={createOpen} onOpenChange={setCreateOpen} kind="dataset" />
    </section>
  );
}
