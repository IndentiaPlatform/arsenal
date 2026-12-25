import { ConfirmAction, OperationErrors } from "../components/ConfirmAction";
/**
 * Distribution & Edge Nodes UI (`/distribution`):
 * Register & health-check Edge Nodes, preview Release Bundle distribution, track jobs.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Activity, Plus, Send, Server } from "lucide-react";
import { useState, type FormEvent } from "react";
import { PageHeading } from "@indentia/ui/ops/shell";
import { KpiStrip } from "@indentia/ui/ops/kpi";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { distribution, lifecycle, queries } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { RegistryPanel } from "./RegistryPanel";

function edgeBadge(st: string): "default" | "secondary" | "destructive" | "outline" {
  if (st === "online" || st === "completed") return "default";
  if (st === "offline" || st === "failed") return "destructive";
  if (st === "degraded" || st === "partial") return "secondary";
  return "outline";
}

export function DistributionPage() {
  const qc = useQueryClient();
  const me = useQuery(queries.me());
  const nl = useI18n().locale === "nl";
  const isAdmin = Boolean(me.data?.is_admin);
  const edges = useQuery({ queryKey: ["distribution", "edges"], queryFn: distribution.listEdges });
  const jobs = useQuery({ queryKey: ["distribution", "jobs"], queryFn: distribution.listJobs });

  const [statusMsg, setStatusMsg] = useState("");
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [region, setRegion] = useState("eu-west");

  const [target, setTarget] = useState("");
  const [jobId, setJobId] = useState("");
  const detail = useQuery({
    queryKey: ["distribution", "jobs", jobId],
    enabled: !!jobId,
    queryFn: () => distribution.getJob(jobId),
  });
  const [bundleName, setBundleName] = useState("");
  const [bundleVersion, setBundleVersion] = useState("");
  const bundles = useQuery({
    queryKey: ["distribution", "bundles"],
    queryFn: () => lifecycle.releaseBundleNames(),
    retry: false,
  });
  const records = useQuery({
    queryKey: ["distribution", "versions", bundleName],
    queryFn: () => lifecycle.bundleRecords(bundleName),
    enabled: !!bundleName,
    retry: false,
  });
  const bundleList = (bundles.data ?? []).filter((b) => !!b.release_bundle_name);
  const versions = (records.data?.versions ?? []).map((v) => v.release_bundle_version).filter(Boolean);
  const selectedVersion = bundleVersion || versions[0] || "";

  const createEdge = useMutation({
    mutationFn: distribution.createEdge,
    onSuccess: async (e) => {
      setName("");
      setUrl("");
      setStatusMsg(nl ? `Edge-node '${e.name}' geregistreerd.` : `Edge node '${e.name}' registered.`);
      await qc.invalidateQueries({ queryKey: ["distribution"] });
    },
  });

  const deleteEdge = useMutation({
    mutationFn: distribution.deleteEdge,
    onSuccess: async () => {
      setStatusMsg(nl ? "Edge-node verwijderd." : "Edge node removed.");
      await qc.invalidateQueries({ queryKey: ["distribution"] });
    },
  });

  const checkHealth = useMutation({
    mutationFn: distribution.checkEdgeHealth,
    onSuccess: async (e) => {
      setStatusMsg(`${nl ? "Status van edge-node" : "Edge health"} '${e.name}' · ${e.status}${e.last_error ? ` (${e.last_error})` : ""}.`);
      await qc.invalidateQueries({ queryKey: ["distribution"] });
    },
  });

  const distributeBundle = useMutation({
    mutationFn: distribution.createJob,
    onSuccess: async (j) => {
      setStatusMsg(`${nl ? "Distributietaak" : "Distribution job"} ${j.release_bundle_name}:${j.release_bundle_version} -> ${j.status}.`);
      await qc.invalidateQueries({ queryKey: ["distribution"] });
    },
  });

  if (edges.isPending || jobs.isPending) return <Loading />;
  if (edges.isError) return <ErrorState error={edges.error} onRetry={() => void edges.refetch()} />;

  if (jobs.isError) return <ErrorState error={jobs.error} onRetry={() => void jobs.refetch()} />;

  const edgeList = edges.data ?? [];
  const jobList = jobs.data ?? [];
  const onlineCount = edgeList.filter((e) => e.status === "online").length;

  const submitEdge = (e: FormEvent) => {
    e.preventDefault();
    createEdge.mutate({ name: name.trim(), url: url.trim(), region: region.trim() || "eu-west" });
  };

  const submitDist = (e: FormEvent) => {
    e.preventDefault();
    distributeBundle.mutate({
      release_bundle_name: bundleName.trim(),
      release_bundle_version: selectedVersion.trim(),
      dry_run: true,
      edge_names: target ? [target] : undefined,
    });
  };

  return (
    <section className="flex flex-col gap-4">
      <PageHeading
        title={nl ? "Distributie en edge-nodes" : "Distribution & Edge Nodes"}
        description={
          nl
            ? "Controleer edge-nodes, bekijk bundelbestemmingen, kopieer OCI-images en verwarm Dragonfly-peers voor."
            : "Check edge connectivity, preview bundle distribution, copy OCI images and preheat Dragonfly peers."
        }
      />
      <OperationErrors operations={[createEdge, deleteEdge, checkHealth, distributeBundle]} />
      {statusMsg ? (
        <Alert role="status">
          <AlertTitle>{nl ? "Distributie" : "Distribution"}</AlertTitle>
          <AlertDescription>{statusMsg}</AlertDescription>
        </Alert>
      ) : null}

      <KpiStrip
        metrics={[
          { id: "edges", label: nl ? "Edge-nodes" : "Edge Nodes", value: String(edgeList.length) },
          { id: "online", label: "Online", value: String(onlineCount) },
          { id: "jobs", label: nl ? "Distributietaken" : "Distribution jobs", value: String(jobList.length) },
        ]}
      />

      <Tabs defaultValue="edges" className="w-full">
        <TabsList className="h-auto flex-wrap">
          <TabsTrigger value="edges">
            {nl ? "Edge-nodes" : "Edge Nodes"} ({edgeList.length})
          </TabsTrigger>
          <TabsTrigger value="jobs">
            {nl ? "Distributietaken" : "Distribution Jobs"} ({jobList.length})
          </TabsTrigger>
          {isAdmin ? <TabsTrigger value="preheat">{nl ? "Dragonfly voorverwarmen" : "Dragonfly preheat"}</TabsTrigger> : null}
          {isAdmin ? <TabsTrigger value="registry">{nl ? "Externe registries" : "External registries"}</TabsTrigger> : null}
        </TabsList>
        {isAdmin ? (
          <TabsContent value="registry" className="pt-2">
            <RegistryPanel mode="push" />
          </TabsContent>
        ) : null}
        {isAdmin ? (
          <TabsContent value="preheat" className="pt-2">
            <RegistryPanel mode="preheat" />
          </TabsContent>
        ) : null}

        <TabsContent value="edges" className="flex flex-col gap-4 pt-2">
          {isAdmin ? (
            <Card>
              <CardHeader>
                <CardTitle className="text-base">{nl ? "Edge-node registreren" : "Register Edge Node"}</CardTitle>
                <CardDescription>
                  {nl
                    ? "Voeg een Arsenal Edge of nevenlocatie toe als bestemming."
                    : "Add an Arsenal Edge or satellite site as a distribution target."}
                </CardDescription>
              </CardHeader>
              <CardContent>
                <form onSubmit={submitEdge} className="grid gap-3 sm:grid-cols-4 items-end">
                  <Field>
                    <FieldLabel htmlFor="edge-name">{nl ? "Naam" : "Name"}</FieldLabel>
                    <Input id="edge-name" placeholder="edge-eu-west-1" value={name} onChange={(e) => setName(e.target.value)} required />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="edge-url">{nl ? "Basis-URL" : "Base URL"}</FieldLabel>
                    <Input
                      id="edge-url"
                      placeholder="https://edge.example.org"
                      value={url}
                      onChange={(e) => setUrl(e.target.value)}
                      required
                    />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="edge-region">{nl ? "Regio" : "Region"}</FieldLabel>
                    <Input id="edge-region" value={region} onChange={(e) => setRegion(e.target.value)} />
                  </Field>
                  <Button type="submit" disabled={createEdge.isPending || !name.trim() || !url.trim()}>
                    <Plus className="size-4 mr-1" /> {nl ? "Node registreren" : "Register Edge"}
                  </Button>
                </form>
              </CardContent>
            </Card>
          ) : null}

          <div className="grid gap-3 md:grid-cols-2">
            {edgeList.map((edge) => (
              <Card key={edge.id}>
                <CardHeader className="flex flex-row items-start justify-between gap-2">
                  <div>
                    <CardTitle className="text-base flex items-center gap-2">
                      <Server className="size-4" /> {edge.display_name}
                    </CardTitle>
                    <CardDescription>
                      {edge.url} · {edge.region}
                    </CardDescription>
                  </div>
                  <Badge variant={edgeBadge(edge.status)}>{edge.status}</Badge>
                </CardHeader>
                <CardContent className="flex flex-wrap items-center gap-2">
                  {isAdmin ? (
                    <>
                      <Button size="sm" variant="outline" onClick={() => checkHealth.mutate(edge.id)} disabled={checkHealth.isPending}>
                        <Activity className="size-3.5 mr-1" /> {nl ? "Gezondheidscontrole" : "Health check"}
                      </Button>
                      <ConfirmAction
                        label={nl ? "Verwijderen" : "Delete"}
                        subject={edge.name}
                        action={() => deleteEdge.mutate(edge.id)}
                        pending={deleteEdge.isPending}
                      />
                    </>
                  ) : null}
                  {edge.last_error ? <p className="w-full text-xs text-destructive">{edge.last_error}</p> : null}
                </CardContent>
              </Card>
            ))}
          </div>
        </TabsContent>

        <TabsContent value="jobs" className="flex flex-col gap-4 pt-2">
          {isAdmin ? (
            <Card>
              <CardHeader>
                <CardTitle className="text-base">{nl ? "Distributievoorbeeld" : "Preview distribution"}</CardTitle>
              </CardHeader>
              <CardContent>
                <p className="ar-caption mb-3">{nl ? "Deze proefrun verstuurt geen artifacts." : "Preview only. No artifacts are sent."}</p>
                <form onSubmit={submitDist} className="grid gap-3 sm:grid-cols-4 items-end">
                  <Field>
                    <FieldLabel htmlFor="dist-rb">{nl ? "Releasebundel" : "Release bundle"}</FieldLabel>
                    <NativeSelect
                      id="dist-rb"
                      required
                      value={bundleName}
                      onChange={(e) => {
                        setBundleName(e.target.value);
                        setBundleVersion("");
                      }}
                    >
                      <NativeSelectOption value="">
                        {bundles.isPending
                          ? nl
                            ? "Releasebundels laden…"
                            : "Loading release bundles…"
                          : bundleList.length === 0
                            ? nl
                              ? "Nog geen releasebundels"
                              : "No release bundles yet"
                            : nl
                              ? "Kies een releasebundel"
                              : "Choose a release bundle"}
                      </NativeSelectOption>
                      {bundleList.map((b) => (
                        <NativeSelectOption key={b.release_bundle_name} value={b.release_bundle_name}>
                          {b.release_bundle_name}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="dist-ver">{nl ? "Versie" : "Version"}</FieldLabel>
                    <NativeSelect
                      id="dist-ver"
                      required
                      value={selectedVersion}
                      disabled={!bundleName || records.isPending}
                      onChange={(e) => setBundleVersion(e.target.value)}
                    >
                      <NativeSelectOption value="">
                        {!bundleName
                          ? nl
                            ? "Kies eerst een bundel"
                            : "Choose a bundle first"
                          : records.isPending
                            ? nl
                              ? "Versies laden…"
                              : "Loading versions…"
                            : versions.length === 0
                              ? nl
                                ? "Geen versies gevonden"
                                : "No versions found"
                              : nl
                                ? "Kies een versie"
                                : "Choose a version"}
                      </NativeSelectOption>
                      {versions.map((v) => (
                        <NativeSelectOption key={v} value={v}>
                          {v}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                  </Field>
                  <label>
                    {nl ? "Doel" : "Target"}
                    <select
                      className="block h-9 w-full border rounded-md bg-background px-2 text-sm"
                      value={target}
                      onChange={(e) => setTarget(e.target.value)}
                    >
                      <option value="">{nl ? "Alle edge-nodes" : "All edges"}</option>
                      {edgeList.map((e) => (
                        <option key={e.id} value={e.name}>
                          {e.display_name}
                        </option>
                      ))}
                    </select>
                  </label>
                  <Button type="submit" disabled={distributeBundle.isPending || !bundleName.trim() || !selectedVersion.trim()}>
                    <Send className="size-4 mr-1" /> {nl ? "Voorbeeld bekijken" : "Preview"}
                  </Button>
                </form>
                {bundles.isError ? <ErrorState error={bundles.error} onRetry={() => void bundles.refetch()} /> : null}
                {records.isError ? <ErrorState error={records.error} onRetry={() => void records.refetch()} /> : null}
              </CardContent>
            </Card>
          ) : null}

          <div className="flex flex-col gap-2">
            {jobId &&
              (detail.isError ? (
                <ErrorState error={detail.error} onRetry={() => detail.refetch()} />
              ) : detail.isPending ? (
                <Loading />
              ) : (
                <div className="ar-box ar-pad">
                  <h2>
                    {detail.data.release_bundle_name} · {detail.data.release_bundle_version}
                  </h2>
                  {detail.data.targets.map((x) => (
                    <div key={x.id}>
                      {x.edge_node_name} · {x.status} · {x.message}
                    </div>
                  ))}
                </div>
              ))}
            {jobList.map((j) => (
              <div key={j.id} className="flex items-center justify-between rounded-md border p-3 text-sm">
                <div>
                  <div className="font-medium">
                    {j.release_bundle_name}:{j.release_bundle_version}
                    {j.dry_run ? (
                      <Badge variant="outline" className="ml-2">
                        {nl ? "proefrun" : "dry-run"}
                      </Badge>
                    ) : null}
                  </div>
                  <div className="text-xs text-muted-foreground">
                    {nl ? "Doelen" : "Targets"} · {j.target_summary.completed ?? 0}/{j.target_summary.total ?? 0}{" "}
                    {nl ? "voltooid · door" : "completed · by"} {j.initiated_by}
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <Badge variant={edgeBadge(j.status)}>{j.status}</Badge>
                  <Button size="sm" variant="outline" onClick={() => setJobId(jobId === j.id ? "" : j.id)} aria-expanded={jobId === j.id}>
                    {nl ? "Doelen" : "Targets"}
                  </Button>
                </div>
              </div>
            ))}
          </div>
        </TabsContent>
      </Tabs>
    </section>
  );
}
