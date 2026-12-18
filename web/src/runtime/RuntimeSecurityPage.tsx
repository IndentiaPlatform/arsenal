import { ConfirmAction, OperationErrors } from "../components/ConfirmAction";
/**
 * Runtime Security UI (`/runtime`):
 * Live Kubernetes/OKD cluster inventory, verified vs shadow image assessment,
 * and vulnerability posture for running workloads.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Boxes, Plus, ShieldAlert, ShieldCheck } from "lucide-react";
import { useState, type FormEvent } from "react";
import { PageHeading } from "@indentia/ui/ops/shell";
import { KpiStrip } from "@indentia/ui/ops/kpi";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { queries, runtimeSecurity } from "../api";
import { ErrorState, Loading } from "../components/State";

export function RuntimeSecurityPage() {
  const qc = useQueryClient();
  const me = useQuery(queries.me());
  const isAdmin = Boolean(me.data?.is_admin);
  const overview = useQuery({ queryKey: ["runtime", "overview"], queryFn: runtimeSecurity.overview });
  const clusters = useQuery({ queryKey: ["runtime", "clusters"], queryFn: runtimeSecurity.listClusters });

  const [selectedClusterId, setSelectedClusterId] = useState<string>("");
  const [shadowOnly, setShadowOnly] = useState(false);
  const [statusMsg, setStatusMsg] = useState("");
  const [name, setName] = useState("");
  const [provider, setProvider] = useState("okd");
  const [environment, setEnvironment] = useState("prod");

  const workloads = useQuery({
    queryKey: ["runtime", "workloads", selectedClusterId, shadowOnly],
    queryFn: () => runtimeSecurity.listWorkloads(selectedClusterId, shadowOnly),
    enabled: Boolean(selectedClusterId),
  });

  const registerCluster = useMutation({
    mutationFn: runtimeSecurity.registerCluster,
    onSuccess: async (c) => {
      setName("");
      setSelectedClusterId(c.id);
      setStatusMsg(
        `Cluster '${c.name}' registered. Push snapshots to POST /api/v1/runtime/clusters/${c.id}/snapshots.`,
      );
      await qc.invalidateQueries({ queryKey: ["runtime"] });
    },
  });

  const deleteCluster = useMutation({
    mutationFn: runtimeSecurity.deleteCluster,
    onSuccess: async () => {
      setSelectedClusterId("");
      setStatusMsg("Cluster removed.");
      await qc.invalidateQueries({ queryKey: ["runtime"] });
    },
  });

  if (overview.isPending || clusters.isPending) return <Loading />;
  if (clusters.isError) return <ErrorState error={clusters.error} onRetry={() => void clusters.refetch()} />;

  if (overview.isError) return <ErrorState error={overview.error} onRetry={() => overview.refetch()} />;
  const ov = overview.data;
  const clusterList = clusters.data ?? [];

  const submitCluster = (e: FormEvent) => {
    e.preventDefault();
    registerCluster.mutate({ name: name.trim(), provider, environment });
  };

  return (
    <section className="flex flex-col gap-4">
      <PageHeading
        title="Runtime Security"
        description="Live cluster inventory correlating running container image digests with Arsenal artifacts, scans, and governance."
      />
      <OperationErrors operations={[registerCluster, deleteCluster]} />
      {statusMsg ? (
        <Alert role="status">
          <AlertTitle>Runtime Security</AlertTitle>
          <AlertDescription>{statusMsg}</AlertDescription>
        </Alert>
      ) : null}

      <KpiStrip
        metrics={[
          { id: "clusters", label: "Clusters", value: `${ov?.connected_clusters ?? 0}/${ov?.total_clusters ?? 0}` },
          { id: "workloads", label: "Running workloads", value: String(ov?.total_workloads ?? 0) },
          { id: "verified", label: "Verified (in Arsenal)", value: String(ov?.verified_workloads ?? 0) },
          { id: "shadow", label: "Shadow images", value: String(ov?.shadow_workloads ?? 0) },
          { id: "vulnerable", label: "Vulnerable (Crit/High)", value: String(ov?.vulnerable_workloads ?? 0) },
        ]}
      />

      {isAdmin ? (
        <Card>
          <CardHeader>
            <CardTitle className="text-base">Register Cluster</CardTitle>
            <CardDescription>Connect an OKD or Kubernetes cluster to report running pod image digests.</CardDescription>
          </CardHeader>
          <CardContent>
            <form onSubmit={submitCluster} className="grid gap-3 sm:grid-cols-4 items-end">
              <Field>
                <FieldLabel htmlFor="rt-name">Cluster name</FieldLabel>
                <Input
                  id="rt-name"
                  placeholder="production-eu"
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  required
                />
              </Field>
              <Field>
                <FieldLabel htmlFor="rt-provider">Provider</FieldLabel>
                <select
                  id="rt-provider"
                  className="h-9 rounded-md border bg-background px-3 text-sm"
                  value={provider}
                  onChange={(e) => setProvider(e.target.value)}
                >
                  <option value="okd">OKD / OpenShift</option>
                  <option value="kubernetes">Kubernetes</option>
                  <option value="eks">AWS EKS</option>
                  <option value="aks">Azure AKS</option>
                  <option value="gke">GCP GKE</option>
                </select>
              </Field>
              <Field>
                <FieldLabel htmlFor="rt-env">Environment</FieldLabel>
                <select
                  id="rt-env"
                  className="h-9 rounded-md border bg-background px-3 text-sm"
                  value={environment}
                  onChange={(e) => setEnvironment(e.target.value)}
                >
                  <option value="prod">Production</option>
                  <option value="staging">Staging</option>
                  <option value="devtest">DevTest</option>
                </select>
              </Field>
              <Button type="submit" disabled={registerCluster.isPending || !name.trim()}>
                <Plus className="size-4 mr-1" /> Register
              </Button>
            </form>
          </CardContent>
        </Card>
      ) : null}

      <div className="grid gap-3 md:grid-cols-3">
        {clusterList.map((c) => (
          <Card key={c.id} className={selectedClusterId === c.id ? "border-primary" : undefined}>
            <CardHeader className="flex flex-row items-start justify-between gap-2">
              <div>
                <CardTitle className="text-base flex items-center gap-2">
                  <Boxes className="size-4" /> {c.display_name}
                </CardTitle>
                <CardDescription>
                  {c.provider} · {c.environment} · {c.region}
                </CardDescription>
              </div>
              <Badge variant={c.status === "connected" ? "default" : "secondary"}>{c.status}</Badge>
            </CardHeader>
            <CardContent className="flex items-center gap-2">
              <Button size="sm" variant="outline" onClick={() => setSelectedClusterId(c.id)}>
                Inspect workloads
              </Button>
              {isAdmin ? (
                <ConfirmAction
                  label="Delete"
                  subject={c.name}
                  action={() => deleteCluster.mutate(c.id)}
                  pending={deleteCluster.isPending}
                />
              ) : null}
            </CardContent>
          </Card>
        ))}
      </div>

      {selectedClusterId ? (
        <Card>
          <CardHeader className="flex flex-row items-center justify-between gap-4">
            <div>
              <CardTitle className="text-base">Live Workload Assessment</CardTitle>
              <CardDescription>
                Ingest endpoint:{" "}
                <code className="font-mono text-xs">POST /api/v1/runtime/clusters/{selectedClusterId}/snapshots</code>
              </CardDescription>
            </div>
            <Field orientation="horizontal">
              <Checkbox id="rt-shadow" checked={shadowOnly} onCheckedChange={(v) => setShadowOnly(v === true)} />
              <FieldLabel htmlFor="rt-shadow" className="font-normal">
                Shadow images only
              </FieldLabel>
            </Field>
          </CardHeader>
          <CardContent className="flex flex-col gap-2 text-sm">
            {workloads.isError ? (
              <ErrorState error={workloads.error} onRetry={() => workloads.refetch()} />
            ) : workloads.isPending ? (
              <Loading />
            ) : (workloads.data ?? []).length === 0 ? (
              <p className="text-muted-foreground">No workloads reported for this cluster yet.</p>
            ) : (
              (workloads.data ?? []).map((w) => (
                <div key={w.id} className="flex flex-wrap items-center justify-between gap-2 rounded-md border p-3">
                  <div>
                    <div className="font-medium">
                      {w.namespace}/{w.workload_name}{" "}
                      <span className="text-xs text-muted-foreground">({w.container_name})</span>
                    </div>
                    <div className="font-mono text-xs text-muted-foreground break-all">{w.image_ref}</div>
                  </div>
                  <div className="flex items-center gap-2">
                    {w.is_verified ? (
                      <Badge variant="default" className="gap-1">
                        <ShieldCheck className="size-3" /> Verified ({w.matched_repo_key})
                      </Badge>
                    ) : (
                      <Badge variant="destructive" className="gap-1">
                        <ShieldAlert className="size-3" /> Shadow image
                      </Badge>
                    )}
                    <Badge variant="outline">
                      {w.vuln_summary.scanned ? (
                        <>
                          C:{w.vuln_summary.critical} H:{w.vuln_summary.high}
                        </>
                      ) : (
                        "Unscanned"
                      )}
                    </Badge>
                  </div>
                </div>
              ))
            )}
          </CardContent>
        </Card>
      ) : null}
    </section>
  );
}
