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

function edgeBadge(st: string): "default" | "secondary" | "destructive" | "outline" {
  if (st === "online" || st === "completed") return "default";
  if (st === "offline" || st === "failed") return "destructive";
  if (st === "degraded" || st === "partial") return "secondary";
  return "outline";
}

export function DistributionPage() {
  const qc = useQueryClient();
  const me = useQuery(queries.me());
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
      setStatusMsg(`Edge node '${e.name}' registered.`);
      await qc.invalidateQueries({ queryKey: ["distribution"] });
    },
  });

  const deleteEdge = useMutation({
    mutationFn: distribution.deleteEdge,
    onSuccess: async () => {
      setStatusMsg("Edge node removed.");
      await qc.invalidateQueries({ queryKey: ["distribution"] });
    },
  });

  const checkHealth = useMutation({
    mutationFn: distribution.checkEdgeHealth,
    onSuccess: async (e) => {
      setStatusMsg(`Edge '${e.name}' health: ${e.status}${e.last_error ? ` (${e.last_error})` : ""}.`);
      await qc.invalidateQueries({ queryKey: ["distribution"] });
    },
  });

  const distributeBundle = useMutation({
    mutationFn: distribution.createJob,
    onSuccess: async (j) => {
      setStatusMsg(`Distribution job ${j.release_bundle_name}:${j.release_bundle_version} -> ${j.status}.`);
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
        title="Distribution & Edge Nodes"
        description="Check edge connectivity, preview bundle distribution and preheat OCI images."
      />
      <OperationErrors operations={[createEdge, deleteEdge, checkHealth, distributeBundle]} />
      {statusMsg ? (
        <Alert role="status">
          <AlertTitle>Distribution</AlertTitle>
          <AlertDescription>{statusMsg}</AlertDescription>
        </Alert>
      ) : null}

      <KpiStrip
        metrics={[
          { id: "edges", label: "Edge Nodes", value: String(edgeList.length) },
          { id: "online", label: "Online", value: String(onlineCount) },
          { id: "jobs", label: "Distribution jobs", value: String(jobList.length) },
        ]}
      />

      <Tabs defaultValue="edges" className="w-full">
        <TabsList>
          <TabsTrigger value="edges">Edge Nodes ({edgeList.length})</TabsTrigger>
          <TabsTrigger value="jobs">Distribution Jobs ({jobList.length})</TabsTrigger>
          {isAdmin ? <TabsTrigger value="preheat">Dragonfly preheat</TabsTrigger> : null}
        </TabsList>
        {isAdmin ? (
          <TabsContent value="preheat" className="pt-2">
            <PreheatPanel />
          </TabsContent>
        ) : null}

        <TabsContent value="edges" className="flex flex-col gap-4 pt-2">
          {isAdmin ? (
            <Card>
              <CardHeader>
                <CardTitle className="text-base">Register Edge Node</CardTitle>
                <CardDescription>Add an Arsenal Edge or satellite site as a distribution target.</CardDescription>
              </CardHeader>
              <CardContent>
                <form onSubmit={submitEdge} className="grid gap-3 sm:grid-cols-4 items-end">
                  <Field>
                    <FieldLabel htmlFor="edge-name">Name</FieldLabel>
                    <Input
                      id="edge-name"
                      placeholder="edge-eu-west-1"
                      value={name}
                      onChange={(e) => setName(e.target.value)}
                      required
                    />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="edge-url">Base URL</FieldLabel>
                    <Input
                      id="edge-url"
                      placeholder="https://edge.example.org"
                      value={url}
                      onChange={(e) => setUrl(e.target.value)}
                      required
                    />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="edge-region">Region</FieldLabel>
                    <Input id="edge-region" value={region} onChange={(e) => setRegion(e.target.value)} />
                  </Field>
                  <Button type="submit" disabled={createEdge.isPending || !name.trim() || !url.trim()}>
                    <Plus className="size-4 mr-1" /> Register Edge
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
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={() => checkHealth.mutate(edge.id)}
                        disabled={checkHealth.isPending}
                      >
                        <Activity className="size-3.5 mr-1" /> Health check
                      </Button>
                      <ConfirmAction
                        label="Delete"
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
                <CardTitle className="text-base">Preview distribution</CardTitle>
              </CardHeader>
              <CardContent>
                <p className="ar-caption mb-3">Preview only. No artifacts are sent.</p>
                <form onSubmit={submitDist} className="grid gap-3 sm:grid-cols-4 items-end">
                  <Field>
                    <FieldLabel htmlFor="dist-rb">Release bundle</FieldLabel>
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
                          ? "Loading release bundles…"
                          : bundleList.length === 0
                            ? "No release bundles yet"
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
                    <FieldLabel htmlFor="dist-ver">Version</FieldLabel>
                    <NativeSelect
                      id="dist-ver"
                      required
                      value={selectedVersion}
                      disabled={!bundleName || records.isPending}
                      onChange={(e) => setBundleVersion(e.target.value)}
                    >
                      <NativeSelectOption value="">
                        {!bundleName
                          ? "Choose a bundle first"
                          : records.isPending
                            ? "Loading versions…"
                            : versions.length === 0
                              ? "No versions found"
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
                    Target
                    <select
                      className="block h-9 w-full border rounded-md bg-background px-2 text-sm"
                      value={target}
                      onChange={(e) => setTarget(e.target.value)}
                    >
                      <option value="">All edges</option>
                      {edgeList.map((e) => (
                        <option key={e.id} value={e.name}>
                          {e.display_name}
                        </option>
                      ))}
                    </select>
                  </label>
                  <Button
                    type="submit"
                    disabled={distributeBundle.isPending || !bundleName.trim() || !selectedVersion.trim()}
                  >
                    <Send className="size-4 mr-1" /> Preview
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
                        dry-run
                      </Badge>
                    ) : null}
                  </div>
                  <div className="text-xs text-muted-foreground">
                    Targets: {j.target_summary.completed ?? 0}/{j.target_summary.total ?? 0} completed · by{" "}
                    {j.initiated_by}
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <Badge variant={edgeBadge(j.status)}>{j.status}</Badge>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => setJobId(jobId === j.id ? "" : j.id)}
                    aria-expanded={jobId === j.id}
                  >
                    Targets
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

function PreheatPanel() {
  const [image, setImage] = useState("");
  const [reference, setReference] = useState("");
  const submit = useMutation({ mutationFn: distribution.preheat, retry: false });
  const refresh = useMutation({ mutationFn: distribution.preheatStatus, retry: false });
  const job = refresh.data ?? submit.data;
  const error = submit.error ?? refresh.error;
  const busy = submit.isPending || refresh.isPending;
  function start(event: FormEvent) {
    event.preventDefault();
    refresh.reset();
    submit.mutate({ image: image.trim(), reference: reference.trim() });
  }
  return (
    <Card>
      <CardHeader>
        <CardTitle className="text-base">Preheat an OCI image</CardTitle>
        <CardDescription>
          Send an image from the configured registry to a Dragonfly seed peer. Use a digest to pin an exact version.
        </CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-4">
        <form onSubmit={start} className="grid items-end gap-3 md:grid-cols-[1fr_1fr_auto]">
          <Field>
            <FieldLabel htmlFor="preheat-image">Image path</FieldLabel>
            <Input
              id="preheat-image"
              required
              maxLength={255}
              placeholder="local/team/app"
              value={image}
              onChange={(e) => setImage(e.target.value)}
            />
          </Field>
          <Field>
            <FieldLabel htmlFor="preheat-reference">Tag or digest</FieldLabel>
            <Input
              id="preheat-reference"
              required
              maxLength={128}
              placeholder="v1.0.0"
              value={reference}
              onChange={(e) => setReference(e.target.value)}
            />
          </Field>
          <Button type="submit" disabled={busy || !image.trim() || !reference.trim()}>
            Start preheat
          </Button>
        </form>
        {error ? (
          <Alert role="alert" variant="destructive">
            <AlertTitle>Dragonfly request failed</AlertTitle>
            <AlertDescription>{error.message}</AlertDescription>
          </Alert>
        ) : null}
        {job ? (
          <div className="flex flex-wrap items-center gap-3 text-sm">
            <span role="status">
              Job #{job.id} · {submit.variables?.image} · {submit.variables?.reference} · {job.state}
            </span>
            <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => refresh.mutate(job.id)}>
              Refresh status
            </Button>
          </div>
        ) : null}
      </CardContent>
    </Card>
  );
}
