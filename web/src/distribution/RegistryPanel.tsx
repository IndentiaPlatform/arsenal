import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { distribution, type PreheatScope, type RegistryJob } from "../api/enterprise";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";

const historyKey = ["distribution", "registry"] as const;

export function parseClusters(raw: string): number[] | null {
  if (!raw.trim()) return [];
  const parts = raw.split(",").map((part) => part.trim());
  if (parts.length > 64 || parts.some((v) => !/^[1-9]\d*$/.test(v) || !Number.isSafeInteger(Number(v)))) return null;
  return new Set(parts).size === parts.length ? parts.map(Number) : null;
}

function TransferRow({ job, busy, onRetry }: { job: RegistryJob; busy: boolean; onRetry: () => void }) {
  const nl = useI18n().locale === "nl";
  const labels: Record<string, string> = nl
    ? { completed: "Voltooid", superseded: "Ingehaald", failed: "Mislukt", in_progress: "Bezig", pending: "In wachtrij" }
    : { completed: "Completed", superseded: "Superseded", failed: "Failed", in_progress: "In progress", pending: "Queued" };
  const details = job.target_summary;
  return (
    <li className="flex flex-wrap justify-between gap-3 border-b py-3 last:border-0">
      <div className="min-w-0 flex-1 text-sm">
        <p className="break-all font-medium">
          {details.image.image} · {details.image.reference}
        </p>
        <p className="break-all">
          {details.destination
            ? details.destination + ":" + details.tag
            : "Dragonfly #" +
              (details.manager_id ?? "…") +
              " · " +
              (details.image.scope ?? "single_seed_peer") +
              (details.image.scheduler_cluster_ids?.length ? " · " + details.image.scheduler_cluster_ids.join(", ") : "")}
        </p>
        {details.digest && <code className="block break-all text-xs">{details.digest}</code>}
        <p className="text-muted-foreground">
          {new Date(job.created_at).toLocaleString(nl ? "nl-NL" : "en-GB")} · {job.initiated_by}
        </p>
        {details.message && <p className="break-words">{details.message}</p>}
      </div>
      <div className="flex items-start gap-2">
        <Badge variant={job.status === "failed" ? "destructive" : "secondary"}>{labels[job.status] ?? job.status}</Badge>
        {job.status === "failed" && (job.operation === "registry_push" || details.manager_id !== null) && (
          <Button type="button" disabled={busy} size="sm" variant="outline" onClick={onRetry}>
            {nl ? "Opnieuw proberen" : "Retry"}
          </Button>
        )}
      </div>
    </li>
  );
}

export function RegistryPanel({ mode }: { mode: "push" | "preheat" }) {
  const nl = useI18n().locale === "nl";
  const external = mode === "push";
  const [image, setImage] = useState("");
  const [reference, setReference] = useState("");
  const [target, setTarget] = useState("");
  const [tag, setTag] = useState("");
  const [scope, setScope] = useState<PreheatScope>("single_seed_peer");
  const [clusters, setClusters] = useState("");
  const clusterIds = parseClusters(clusters);
  const qc = useQueryClient();
  const refresh = () => qc.invalidateQueries({ queryKey: historyKey });
  const inventory = useQuery({
    queryKey: historyKey,
    queryFn: distribution.registryJobs,
    retry: false,
    refetchInterval: (q) => (q.state.data?.jobs.some((j) => ["pending", "in_progress"].includes(j.status)) ? 5000 : false),
  });
  const preheat = useMutation({ mutationFn: distribution.preheat, retry: false, onSuccess: refresh });
  const push = useMutation({ mutationFn: distribution.registryPush, retry: false, onSuccess: refresh });
  const retry = useMutation({ mutationFn: distribution.registryRetry, retry: false, onSuccess: refresh });
  const jobId = preheat.data?.id;
  const live = useQuery({
    queryKey: ["dragonfly", jobId],
    queryFn: () => distribution.preheatStatus(jobId!),
    enabled: false,
    retry: false,
  });
  const job = live.data ?? preheat.data;
  const error = push.error ?? preheat.error ?? live.error;
  const busy = push.isPending || preheat.isPending || live.isFetching;
  const targets = inventory.data?.targets ?? [];
  const selection = targets.find((t) => t.id === target);
  const jobs = (inventory.data?.jobs ?? []).filter((j) => j.operation === (external ? "registry_push" : "registry_preheat"));
  const copy = jobs.find((entry) => entry.id === push.data?.id);
  const recordedState = jobs.find((entry) => entry.target_summary.manager_id === jobId)?.target_summary.message;
  const managerState = recordedState === "SUCCESS" || recordedState === "FAILURE" ? recordedState : job?.state;
  const validSource = !!selection && image.trim().startsWith(selection.repository + "/");
  const validTag = /^[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,127}$/.test(tag.trim());
  const canSubmit = !busy && image.trim() && reference.trim() && (external ? validSource && validTag : !!clusterIds);
  function start(event: FormEvent) {
    event.preventDefault();
    if (!canSubmit) return;
    const source = { image: image.trim(), reference: reference.trim() };
    if (external) push.mutate({ ...source, target, tag: tag.trim() });
    else
      preheat.mutate({
        ...source,
        ...(scope !== "single_seed_peer" ? { scope } : {}),
        ...(clusterIds?.length ? { scheduler_cluster_ids: clusterIds } : {}),
      });
  }

  return (
    <div className="grid gap-4">
      <Card>
        <CardHeader>
          <CardTitle className="text-base">
            {external
              ? nl
                ? "OCI-image naar een externe registry kopiëren"
                : "Copy an OCI image to an external registry"
              : nl
                ? "Een OCI-image voorverwarmen"
                : "Preheat an OCI image"}
          </CardTitle>
          <CardDescription>
            {external
              ? nl
                ? "Arsenal legt de brondigest vast en kopieert alle platformen en lagen. De doeltag kan worden overschreven."
                : "Arsenal pins the source digest and copies every platform and layer. This can replace the destination tag."
              : nl
                ? "Selecteer de peers en clusters. Gebruik een digest om de versie vast te leggen."
                : "Choose the peers and clusters. Use a digest to pin an exact version."}
          </CardDescription>
        </CardHeader>
        <CardContent className="flex flex-col gap-4">
          <form onSubmit={start} className="grid items-start gap-3 sm:grid-cols-2">
            {external && (
              <Field className="sm:col-span-2">
                <FieldLabel htmlFor="registry-target">{nl ? "Doelregistry" : "Destination registry"}</FieldLabel>
                <NativeSelect id="registry-target" value={target} onChange={(e) => setTarget(e.target.value)}>
                  <NativeSelectOption value="">{nl ? "Kies een bestemming" : "Select a destination"}</NativeSelectOption>
                  {targets.map((t) => (
                    <NativeSelectOption key={t.id} value={t.id}>
                      {t.id} · {t.repository} → {t.registry}/{t.namespace}
                      {t.on_push ? (nl ? " · automatisch bij push" : " · automatic on push") : ""}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
                {inventory.isSuccess && !targets.length && (
                  <p className="text-sm">{nl ? "Er zijn geen externe registries ingesteld." : "No external registries configured."}</p>
                )}
              </Field>
            )}
            <Field>
              <FieldLabel htmlFor={mode + "-image"}>{nl ? "Imagepad" : "Image path"}</FieldLabel>
              <Input
                id={mode + "-image"}
                required
                maxLength={255}
                placeholder={(selection?.repository ?? "local") + "/team/app"}
                value={image}
                onChange={(e) => setImage(e.target.value)}
              />
              {selection && image && !validSource && (
                <p className="text-sm">
                  {nl ? "Begin het pad met " : "Start the path with "}
                  {selection.repository}/
                </p>
              )}
            </Field>
            <Field>
              <FieldLabel htmlFor={mode + "-reference"}>{nl ? "Tag of digest" : "Tag or digest"}</FieldLabel>
              <Input
                id={mode + "-reference"}
                required
                maxLength={128}
                placeholder="v1.0.0"
                value={reference}
                onChange={(e) => setReference(e.target.value)}
              />
            </Field>
            {external ? (
              <Field>
                <FieldLabel htmlFor="registry-tag">{nl ? "Doeltag" : "Destination tag"}</FieldLabel>
                <Input
                  id="registry-tag"
                  value={tag}
                  required
                  maxLength={128}
                  aria-invalid={!!tag && !validTag}
                  onChange={(e) => setTag(e.target.value)}
                />
                {selection && validSource && validTag && (
                  <code className="break-all text-xs">
                    {selection.registry}/{selection.namespace}/{image.trim().split("/").slice(1).join("/")}:{tag.trim()}
                  </code>
                )}
              </Field>
            ) : (
              <>
                <Field>
                  <FieldLabel htmlFor="preheat-scope">{nl ? "Bereik" : "Scope"}</FieldLabel>
                  <NativeSelect id="preheat-scope" value={scope} onChange={(e) => setScope(e.target.value as PreheatScope)}>
                    <NativeSelectOption value="single_seed_peer">{nl ? "Eén seed peer" : "Single seed peer"}</NativeSelectOption>
                    <NativeSelectOption value="all_seed_peers">{nl ? "Alle seed peers" : "All seed peers"}</NativeSelectOption>
                    <NativeSelectOption value="all_peers">{nl ? "Alle peers" : "All peers"}</NativeSelectOption>
                  </NativeSelect>
                </Field>
                <Field>
                  <FieldLabel htmlFor="preheat-clusters">{nl ? "Schedulercluster-ID’s" : "Scheduler cluster IDs"}</FieldLabel>
                  <Input
                    id="preheat-clusters"
                    placeholder="1, 3"
                    value={clusters}
                    aria-invalid={!clusterIds}
                    onChange={(e) => setClusters(e.target.value)}
                  />
                  <p className="text-xs">
                    {clusterIds
                      ? nl
                        ? "Leeg betekent alle clusters."
                        : "Leave empty for all clusters."
                      : nl
                        ? "Vul maximaal 64 unieke positieve ID’s in."
                        : "Enter up to 64 distinct positive IDs."}
                  </p>
                </Field>
              </>
            )}
            <div className="sm:col-span-2">
              <Button type="submit" disabled={!canSubmit}>
                {external ? (nl ? "Kopie starten" : "Start copy") : nl ? "Voorverwarmen starten" : "Start preheat"}
              </Button>
            </div>
          </form>
          {error && (
            <Alert role="alert" variant="destructive">
              <AlertTitle>
                {external ? (nl ? "Kopiëren mislukt" : "Copy failed") : nl ? "Dragonfly-verzoek mislukt" : "Dragonfly request failed"}
              </AlertTitle>
              <AlertDescription>{error.message}</AlertDescription>
            </Alert>
          )}
          {push.data && (!copy || copy.status === "pending") && (
            <p role="status">
              {nl ? "In wachtrij" : "Queued"} · {push.data.target_summary.digest}
            </p>
          )}
          {job && (
            <div className="flex flex-wrap items-center gap-3 text-sm">
              <span role="status">
                {nl ? "Taak" : "Job"} #{job.id} · {preheat.variables?.image} · {preheat.variables?.reference} · {managerState}
              </span>
              <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => void live.refetch()}>
                {nl ? "Status vernieuwen" : "Refresh status"}
              </Button>
            </div>
          )}
        </CardContent>
      </Card>
      <Card>
        <CardHeader>
          <CardTitle className="text-base">{nl ? "Taakgeschiedenis" : "Job history"}</CardTitle>
          <CardDescription>
            {nl
              ? "De laatste 100 distributietaken, gefilterd op deze bewerking."
              : "The latest 100 distribution jobs, filtered to this operation."}
          </CardDescription>
        </CardHeader>
        <CardContent>
          {inventory.isPending ? (
            <Loading />
          ) : inventory.error ? (
            <ErrorState error={inventory.error} onRetry={() => void refresh()} />
          ) : jobs.length ? (
            <ul>
              {jobs.map((j) => (
                <TransferRow key={j.id} job={j} busy={retry.isPending} onRetry={() => retry.mutate(j.id)} />
              ))}
            </ul>
          ) : (
            <p className="text-muted-foreground text-sm">{nl ? "Nog geen taken." : "No jobs yet."}</p>
          )}
          {retry.error && <ErrorState error={retry.error} />}
        </CardContent>
      </Card>
    </div>
  );
}
