/**
 * AppTrust-compatible Governance UI (`/governance`):
 * Applications, Policies & Rules, Evaluations, Waivers, and Activity Log.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CheckCircle2, Play, Plus, Shield, Trash2, XCircle } from "lucide-react";
import { useState, type FormEvent } from "react";
import { PageHeading } from "@indentia/ui/ops/shell";
import { KpiStrip } from "@indentia/ui/ops/kpi";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { governance, queries } from "../api";
import { ErrorState, Loading } from "../components/State";

function statusVariant(st: string): "default" | "secondary" | "destructive" | "outline" {
  if (st === "passed" || st === "approved") return "default";
  if (st === "failed" || st === "rejected" || st === "revoked") return "destructive";
  if (st === "warned" || st === "pending") return "secondary";
  return "outline";
}

export function GovernancePage() {
  const qc = useQueryClient();
  const me = useQuery(queries.me());
  const isAdmin = Boolean(me.data?.is_admin);
  const apps = useQuery({ queryKey: ["governance", "apps"], queryFn: () => governance.listApplications() });
  const policies = useQuery({ queryKey: ["governance", "policies"], queryFn: governance.listPolicies });
  const waivers = useQuery({ queryKey: ["governance", "waivers"], queryFn: governance.listWaivers });
  const activity = useQuery({ queryKey: ["governance", "activity"], queryFn: governance.listActivity });

  const [statusMsg, setStatusMsg] = useState("");
  const [appKey, setAppKey] = useState("");
  const [appName, setAppName] = useState("");
  const [appCriticality, setAppCriticality] = useState("high");

  const [polKey, setPolKey] = useState("");
  const [polName, setPolName] = useState("");
  const [polMaxCrit, setPolMaxCrit] = useState("0");
  const [polEnforcement, setPolEnforcement] = useState("enforce");

  const [selectedApp, setSelectedApp] = useState<string>("");
  const evals = useQuery({
    queryKey: ["governance", "evals", selectedApp],
    queryFn: () => governance.listEvaluations(selectedApp),
    enabled: Boolean(selectedApp),
  });

  const createApp = useMutation({
    mutationFn: governance.createApplication,
    onSuccess: async (a) => {
      setAppKey("");
      setAppName("");
      setSelectedApp(a.key);
      setStatusMsg(`Application '${a.name}' created.`);
      await qc.invalidateQueries({ queryKey: ["governance"] });
    },
  });

  const deleteApp = useMutation({
    mutationFn: governance.deleteApplication,
    onSuccess: async () => {
      setStatusMsg("Application deleted.");
      await qc.invalidateQueries({ queryKey: ["governance"] });
    },
  });

  const createPolicy = useMutation({
    mutationFn: governance.createPolicy,
    onSuccess: async (p) => {
      setPolKey("");
      setPolName("");
      setStatusMsg(`Policy '${p.name}' created.`);
      await qc.invalidateQueries({ queryKey: ["governance"] });
    },
  });

  const deletePolicy = useMutation({
    mutationFn: governance.deletePolicy,
    onSuccess: async () => {
      setStatusMsg("Policy deleted.");
      await qc.invalidateQueries({ queryKey: ["governance"] });
    },
  });

  const runEval = useMutation({
    mutationFn: (key: string) =>
      governance.runEvaluation(key, {
        stage: "prod",
        facts: { critical_vulns: 0, high_vulns: 0, signed: true },
      }),
    onSuccess: async (ev) => {
      setStatusMsg(`Evaluation completed: ${ev.status.toUpperCase()} (${ev.summary.passed ?? 0} passed, ${ev.summary.failed ?? 0} failed).`);
      await qc.invalidateQueries({ queryKey: ["governance"] });
    },
  });

  const approveWaiver = useMutation({
    mutationFn: governance.approveWaiver,
    onSuccess: async () => {
      setStatusMsg("Waiver approved.");
      await qc.invalidateQueries({ queryKey: ["governance"] });
    },
  });

  const revokeWaiver = useMutation({
    mutationFn: governance.revokeWaiver,
    onSuccess: async () => {
      setStatusMsg("Waiver revoked.");
      await qc.invalidateQueries({ queryKey: ["governance"] });
    },
  });

  if (apps.isPending || policies.isPending) return <Loading />;
  if (apps.isError) return <ErrorState error={apps.error} onRetry={() => void apps.refetch()} />;

  const appList = apps.data ?? [];
  const policyList = policies.data ?? [];
  const waiverList = waivers.data ?? [];
  const activityList = activity.data ?? [];
  const pendingWaivers = waiverList.filter((w) => w.status === "pending").length;

  const submitApp = (e: FormEvent) => {
    e.preventDefault();
    createApp.mutate({ key: appKey.trim(), name: appName.trim(), criticality: appCriticality });
  };

  const submitPolicy = (e: FormEvent) => {
    e.preventDefault();
    createPolicy.mutate({
      key: polKey.trim(),
      name: polName.trim(),
      policy_type: "security",
      enforcement: polEnforcement,
      rules: [
        { type: "max_critical_vulns", max: Number(polMaxCrit) || 0 },
        { type: "require_signature", required: true },
      ],
    });
  };

  return (
    <section className="flex flex-col gap-4">
      <PageHeading
        title="AppTrust Governance"
        description="Manage applications, compliance policies, stage evaluations, waivers, and governance audit logs."
      />
      {statusMsg ? (
        <Alert role="status">
          <AlertTitle>Governance</AlertTitle>
          <AlertDescription>{statusMsg}</AlertDescription>
        </Alert>
      ) : null}

      <KpiStrip
        metrics={[
          { id: "apps", label: "Applications", value: String(appList.length) },
          { id: "policies", label: "Active policies", value: String(policyList.filter((p) => p.enabled).length) },
          { id: "waivers", label: "Pending waivers", value: String(pendingWaivers) },
          { id: "activity", label: "Audit events", value: String(activityList.length) },
        ]}
      />

      <Tabs defaultValue="applications" className="w-full">
        <TabsList>
          <TabsTrigger value="applications">Applications ({appList.length})</TabsTrigger>
          <TabsTrigger value="policies">Policies ({policyList.length})</TabsTrigger>
          <TabsTrigger value="waivers">Waivers ({waiverList.length})</TabsTrigger>
          <TabsTrigger value="activity">Activity Log</TabsTrigger>
        </TabsList>

        <TabsContent value="applications" className="flex flex-col gap-4 pt-2">
          {isAdmin ? (
            <Card>
              <CardHeader>
                <CardTitle className="text-base">Register Application</CardTitle>
                <CardDescription>Group repositories and release bundles under a governed application.</CardDescription>
              </CardHeader>
              <CardContent>
                <form onSubmit={submitApp} className="grid gap-3 sm:grid-cols-4 items-end">
                  <Field>
                    <FieldLabel htmlFor="gov-app-key">Key</FieldLabel>
                    <Input id="gov-app-key" placeholder="indentia-core" value={appKey} onChange={(e) => setAppKey(e.target.value)} required />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="gov-app-name">Name</FieldLabel>
                    <Input id="gov-app-name" placeholder="Indentia Core" value={appName} onChange={(e) => setAppName(e.target.value)} required />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="gov-app-crit">Criticality</FieldLabel>
                    <select
                      id="gov-app-crit"
                      className="h-9 rounded-md border bg-background px-3 text-sm"
                      value={appCriticality}
                      onChange={(e) => setAppCriticality(e.target.value)}
                    >
                      <option value="low">Low</option>
                      <option value="medium">Medium</option>
                      <option value="high">High</option>
                      <option value="critical">Critical</option>
                    </select>
                  </Field>
                  <Button type="submit" disabled={createApp.isPending || !appKey.trim() || !appName.trim()}>
                    <Plus className="size-4 mr-1" /> Register
                  </Button>
                </form>
              </CardContent>
            </Card>
          ) : null}

          <div className="grid gap-3 md:grid-cols-2">
            {appList.map((app) => (
              <Card key={app.id}>
                <CardHeader className="flex flex-row items-start justify-between gap-2">
                  <div>
                    <CardTitle className="text-base flex items-center gap-2">
                      <Shield className="size-4" /> {app.name}
                    </CardTitle>
                    <CardDescription>{app.key} · project: {app.project_key}</CardDescription>
                  </div>
                  <Badge variant={app.criticality === "critical" ? "destructive" : "secondary"}>{app.criticality}</Badge>
                </CardHeader>
                <CardContent className="flex flex-wrap items-center gap-2">
                  <Button size="sm" variant="outline" onClick={() => setSelectedApp(app.key)}>
                    Evaluations
                  </Button>
                  <Button size="sm" onClick={() => { setSelectedApp(app.key); runEval.mutate(app.key); }} disabled={runEval.isPending}>
                    <Play className="size-3.5 mr-1" /> Evaluate prod
                  </Button>
                  {isAdmin ? (
                    <Button size="sm" variant="ghost" onClick={() => deleteApp.mutate(app.key)}>
                      <Trash2 className="size-3.5" />
                    </Button>
                  ) : null}
                </CardContent>
              </Card>
            ))}
          </div>

          {selectedApp ? (
            <Card>
              <CardHeader>
                <CardTitle className="text-base">Evaluations for {selectedApp}</CardTitle>
              </CardHeader>
              <CardContent className="flex flex-col gap-2 text-sm">
                {(evals.data ?? []).length === 0 ? (
                  <p className="text-muted-foreground">No evaluations recorded yet. Click "Evaluate prod" above.</p>
                ) : (
                  (evals.data ?? []).map((ev) => (
                    <div key={ev.id} className="flex items-center justify-between rounded-md border p-2.5">
                      <div>
                        <span className="font-medium">Stage: {ev.stage}</span>
                        <span className="ml-2 text-xs text-muted-foreground">
                          by {ev.evaluated_by} · {new Date(ev.evaluated_at).toLocaleString()}
                        </span>
                      </div>
                      <Badge variant={statusVariant(ev.status)}>{ev.status}</Badge>
                    </div>
                  ))
                )}
              </CardContent>
            </Card>
          ) : null}
        </TabsContent>

        <TabsContent value="policies" className="flex flex-col gap-4 pt-2">
          {isAdmin ? (
            <Card>
              <CardHeader>
                <CardTitle className="text-base">Create Governance Policy</CardTitle>
              </CardHeader>
              <CardContent>
                <form onSubmit={submitPolicy} className="grid gap-3 sm:grid-cols-5 items-end">
                  <Field>
                    <FieldLabel htmlFor="pol-key">Key</FieldLabel>
                    <Input id="pol-key" placeholder="prod-zero-critical" value={polKey} onChange={(e) => setPolKey(e.target.value)} required />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="pol-name">Name</FieldLabel>
                    <Input id="pol-name" placeholder="Zero Critical CVEs" value={polName} onChange={(e) => setPolName(e.target.value)} required />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="pol-max">Max critical CVEs</FieldLabel>
                    <Input id="pol-max" type="number" min="0" value={polMaxCrit} onChange={(e) => setPolMaxCrit(e.target.value)} />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="pol-enf">Enforcement</FieldLabel>
                    <select
                      id="pol-enf"
                      className="h-9 rounded-md border bg-background px-3 text-sm"
                      value={polEnforcement}
                      onChange={(e) => setPolEnforcement(e.target.value)}
                    >
                      <option value="enforce">Enforce</option>
                      <option value="warn">Warn</option>
                    </select>
                  </Field>
                  <Button type="submit" disabled={createPolicy.isPending || !polKey.trim() || !polName.trim()}>
                    <Plus className="size-4 mr-1" /> Create
                  </Button>
                </form>
              </CardContent>
            </Card>
          ) : null}

          <div className="flex flex-col gap-2">
            {policyList.map((p) => (
              <div key={p.id} className="flex items-center justify-between rounded-md border p-3 text-sm">
                <div>
                  <div className="font-medium">{p.name} <span className="text-xs text-muted-foreground">({p.key})</span></div>
                  <div className="text-xs text-muted-foreground">
                    Type: {p.policy_type} · Rules: {p.rules.length} · Stages: {p.stage_scope.length ? p.stage_scope.join(", ") : "all"}
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <Badge variant={p.enforcement === "enforce" ? "default" : "secondary"}>{p.enforcement}</Badge>
                  {isAdmin ? (
                    <Button size="sm" variant="ghost" onClick={() => deletePolicy.mutate(p.key)}>
                      <Trash2 className="size-3.5" />
                    </Button>
                  ) : null}
                </div>
              </div>
            ))}
          </div>
        </TabsContent>

        <TabsContent value="waivers" className="flex flex-col gap-2 pt-2">
          {waiverList.length === 0 ? (
            <p className="text-sm text-muted-foreground">No waivers requested.</p>
          ) : (
            waiverList.map((w) => (
              <div key={w.id} className="flex items-center justify-between rounded-md border p-3 text-sm">
                <div>
                  <div className="font-medium">{w.policy_key} — {w.reason}</div>
                  <div className="text-xs text-muted-foreground">Requested by {w.requested_by}</div>
                </div>
                <div className="flex items-center gap-2">
                  <Badge variant={statusVariant(w.status)}>{w.status}</Badge>
                  {isAdmin && w.status === "pending" ? (
                    <Button size="sm" onClick={() => approveWaiver.mutate(w.id)}>
                      <CheckCircle2 className="size-3.5 mr-1" /> Approve
                    </Button>
                  ) : null}
                  {isAdmin && w.status === "approved" ? (
                    <Button size="sm" variant="destructive" onClick={() => revokeWaiver.mutate(w.id)}>
                      <XCircle className="size-3.5 mr-1" /> Revoke
                    </Button>
                  ) : null}
                </div>
              </div>
            ))
          )}
        </TabsContent>

        <TabsContent value="activity" className="flex flex-col gap-2 pt-2 text-sm">
          {activityList.map((a) => (
            <div key={a.id} className="flex items-center justify-between rounded-md border p-2.5">
              <div>
                <span className="font-mono text-xs">{a.action}</span>
                <span className="ml-2 text-muted-foreground">{a.resource_type}/{a.resource_id} by {a.actor}</span>
              </div>
              <span className="text-xs text-muted-foreground">{new Date(a.created_at).toLocaleString()}</span>
            </div>
          ))}
        </TabsContent>
      </Tabs>
    </section>
  );
}
