import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Container, RefreshCw } from "lucide-react";
import { useState } from "react";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { buildUrl } from "../api/http";
import { registryBuilds, type BuildPlan, type PlanDetails, type RegistryRun } from "../api/registryBuilds";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { SwitchField } from "../repositories/fields";
import { Refusal } from "./BuildDialogs";

const finished = ["published", "failed", "canceled", "skipped", "unverified"];

function Outcome({ run, image }: { run: RegistryRun; image: string }) {
  const nl = useI18n().locale === "nl";
  const status: Record<string, string> = nl
    ? {
        published: "Gepubliceerd",
        unverified: "Publicatie onbevestigd",
        failed: "Mislukt",
        canceled: "Geannuleerd",
        skipped: "Overgeslagen",
        running: "Bezig",
        created: "Aangemaakt",
        manual: "Handmatige stap vereist",
        pending: "In wachtrij",
        preparing: "Voorbereiden",
      }
    : {
        published: "Published",
        unverified: "Publication unverified",
        failed: "Failed",
        canceled: "Canceled",
        skipped: "Skipped",
        running: "Running",
        created: "Created",
        manual: "Manual step required",
        pending: "Pending",
        preparing: "Preparing",
      };
  return (
    <section className="space-y-2 rounded-md border p-3 text-sm" aria-live="polite">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <a className="underline underline-offset-4" href={run.url} target="_blank" rel="noopener noreferrer">
          GitLab #{run.id}
        </a>
        <Badge variant={run.status === "failed" ? "destructive" : "secondary"}>{status[run.status] ?? run.status}</Badge>
      </div>
      <code className="block break-all">
        {image}:{run.commit}
      </code>
      {run.digest && (
        <code className="block break-all">
          {image}@{run.digest}
        </code>
      )}
      {run.status === "unverified" && (
        <p className="text-muted-foreground">
          {nl
            ? "De pipeline is geslaagd. Arsenal kon de digest van de build niet bevestigen aan de hand van de lokale tag."
            : "The pipeline succeeded. Arsenal could not match the build digest to the local tag."}
        </p>
      )}
    </section>
  );
}

function Plan({ plan }: { plan: BuildPlan }) {
  const { locale } = useI18n();
  const nl = locale === "nl";
  const client = useQueryClient();
  const queryKey = ["registry-builds", plan.key];
  const details = useQuery({
    queryKey,
    queryFn: ({ signal }) => registryBuilds.details(plan.key, signal),
    refetchInterval: ({ state }) => (state.data?.latest && !finished.includes(state.data.latest.status) ? 6000 : false),
    retry: false,
  });
  const start = useMutation({
    mutationFn: (commit: string) => registryBuilds.start(plan.key, commit),
    onSuccess: async (run) => {
      await client.cancelQueries({ queryKey });
      client.setQueryData<PlanDetails>(
        queryKey,
        (old) => old && { ...old, latest: { ...run, status: run.status === "success" ? "unverified" : run.status } },
      );
      await client.invalidateQueries({ queryKey });
    },
  });
  const toggle = useMutation({
    mutationFn: (enabled: boolean) => registryBuilds.trigger(plan.key, enabled),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey });
    },
  });
  const data = details.data;
  if (details.isError) return <ErrorState error={details.error} onRetry={() => void details.refetch()} />;
  if (!data) return <Loading />;
  const hook = new URL(buildUrl("/api/v1/registry-hooks/" + encodeURIComponent(plan.key)), window.location.origin).href;
  const retry = data.latest?.commit === data.head && ["failed", "canceled", "skipped"].includes(data.latest.status);
  const allow = data.latest?.commit !== data.head || retry;
  return (
    <div className="space-y-4">
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 text-sm [&_dt]:text-muted-foreground">
        <dt>GitLab</dt>
        <dd>
          #{plan.project} · {plan.branch}
        </dd>
        <dt>Dockerfile</dt>
        <dd className="break-all">{plan.dockerfile}</dd>
        <dt>{nl ? "Doelimage" : "Target image"}</dt>
        <dd className="break-all">
          <code>
            {plan.image}:{data.head}
          </code>
        </dd>
      </dl>
      <div className="flex flex-wrap gap-2">
        <Button disabled={!allow || start.isPending || details.isFetching} onClick={() => start.mutate(data.head)}>
          {start.isPending
            ? nl
              ? "Starten…"
              : "Starting…"
            : retry
              ? nl
                ? "Opnieuw bouwen"
                : "Retry build"
              : nl
                ? "Image bouwen"
                : "Build image"}
        </Button>
        <Button
          variant="outline"
          disabled={details.isFetching}
          onClick={() => {
            start.reset();
            void details.refetch();
          }}
        >
          <RefreshCw aria-hidden="true" />
          {nl ? "Vernieuwen" : "Refresh"}
        </Button>
      </div>
      {start.isError && <Refusal error={start.error} />}
      {data.latest && <Outcome run={data.latest} image={plan.image} />}
      <SwitchField
        id="registry-push-trigger"
        label={nl ? "Bouwen bij een Git-push" : "Build on Git push"}
        disabled={!data.hook_configured || toggle.isPending}
        checked={data.hook_enabled}
        onChange={(v) => toggle.mutate(v)}
        hint={
          data.hook_configured
            ? nl
              ? "Stel in GitLab de push-webhook voor deze branch in."
              : "Set up the GitLab push webhook for this branch."
            : nl
              ? "Configureer eerst het webhookgeheim voor dit buildplan."
              : "Configure this plan’s webhook secret first."
        }
      />
      {data.hook_configured && <code className="block break-all text-xs">{hook}</code>}
      {toggle.isError && <Refusal error={toggle.error} />}
    </div>
  );
}

function Plans() {
  const nl = useI18n().locale === "nl";
  const [selected, setSelected] = useState("");
  const plans = useQuery({
    queryKey: ["registry-build-plans"],
    queryFn: ({ signal }) => registryBuilds.plans(signal),
    retry: false,
  });
  if (plans.isPending) return <Loading />;
  if (plans.isError) return <ErrorState error={plans.error} onRetry={() => void plans.refetch()} />;
  const plan = plans.data.find((p) => p.key === selected) ?? plans.data[0];
  if (!plan)
    return (
      <p className="text-sm">
        {nl
          ? "Er zijn geen buildplannen ingesteld. Configureer ARSENAL_IMAGE_BUILDS op de server."
          : "No build plans configured. Set ARSENAL_IMAGE_BUILDS on the server."}
      </p>
    );
  return (
    <>
      <div className="space-y-1">
        <label htmlFor="registry-plan" className="text-sm font-medium">
          {nl ? "Buildplan" : "Build plan"}
        </label>
        <NativeSelect id="registry-plan" value={plan.key} onChange={(e) => setSelected(e.target.value)}>
          {plans.data.map((p) => (
            <NativeSelectOption key={p.key} value={p.key}>
              {p.key}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </div>
      <Plan key={plan.key} plan={plan} />
    </>
  );
}

export function RegistryBuilds() {
  const { locale, t } = useI18n();
  const nl = locale === "nl";
  const [open, setOpen] = useState(false);
  const label = nl ? "Containerimages bouwen" : "Container builds";
  return (
    <>
      <Button variant="outline" onClick={() => setOpen(true)}>
        <Container aria-hidden="true" />
        {label}
      </Button>
      {open && (
        <Dialog open onOpenChange={setOpen}>
          <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-xl">
            <DialogHeader>
              <DialogTitle>{label}</DialogTitle>
              <DialogDescription>
                {nl
                  ? "Bouw een Dockerfile van een beschermde branch op een GitLab-runner. De volledige commit-SHA wordt de imagetag."
                  : "Build a Dockerfile from a protected branch on a GitLab runner. The full commit SHA becomes the image tag."}
              </DialogDescription>
            </DialogHeader>
            <Plans />
          </DialogContent>
        </Dialog>
      )}
    </>
  );
}
