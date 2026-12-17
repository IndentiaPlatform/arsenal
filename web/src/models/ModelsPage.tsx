import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { useI18n } from "../i18n/i18n";
import { models, type Job } from "../api/models";
import { apiBase } from "../api/http";
import { ErrorState, Loading } from "../components/State";

const active = (job?: Job) => job?.state === "running" || job?.state === "publishing";
const bytes = (size: number) => Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 2 }).format(size) + "B";

export function ModelsPage() {
  const { t } = useI18n();
  const [repo, setRepo] = useState("models");
  const [source, setSource] = useState("");
  const [model, setModel] = useState("");
  const [revision, setRevision] = useState("main");
  const [selected, select] = useState("");
  const sources = useQuery({ queryKey: ["model-sources"], queryFn: models.sources });
  const sync = useMutation({ mutationFn: models.start, retry: false });
  const id = sync.data?.id;
  const progress = useQuery({
    queryKey: ["model-transfer", id],
    enabled: !!id,
    queryFn: () => models.status(id!),
    refetchInterval: (q) => (active(q.state.data) ? 1000 : false),
  });
  const job = progress.data ?? sync.data;
  const cancel = useMutation({ mutationFn: models.cancel, onSuccess: () => void progress.refetch() });
  const busy = sync.isPending || active(job);
  const valid = /^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,254}$/.test(repo);
  const catalog = useQuery({ queryKey: ["model-catalog", repo, job?.state], enabled: valid, queryFn: () => models.catalog(repo) });
  const current = sources.data?.find((s) => s.name === source) ?? sources.data?.[0];
  const error = sources.error ?? sync.error ?? progress.error ?? cancel.error;
  function submit(e: FormEvent) {
    e.preventDefault();
    if (!current || busy || !valid) return;
    cancel.reset();
    select("");
    sync.mutate({ repository: repo, model: model.trim(), source: current.name, revision: revision.trim() });
  }
  return (
    <section className="flex flex-col gap-4">
      <PageHeading title={t("nav.models")} description={t("models.intro")} />
      <Card>
        <CardHeader>
          <CardTitle>{t("models.sync")}</CardTitle>
          <CardDescription>{t("models.credentials")}</CardDescription>
        </CardHeader>
        <CardContent className="flex flex-col gap-3">
          <form onSubmit={submit} className="grid gap-3 items-end md:grid-cols-2 xl:grid-cols-4">
            <Field>
              <FieldLabel htmlFor="model-source">{t("models.source")}</FieldLabel>
              <select
                id="model-source"
                className="rounded-md border bg-background h-9 px-2 text-sm"
                disabled={!current || busy}
                value={current?.name ?? ""}
                onChange={(e) => setSource(e.target.value)}
              >
                {sources.data?.map((s) => (
                  <option key={s.name} value={s.name}>
                    {s.name} · {s.endpoint}
                  </option>
                ))}
              </select>
            </Field>
            <Field>
              <FieldLabel htmlFor="model-id">Model</FieldLabel>
              <Input
                required
                id="model-id"
                placeholder="team/model"
                disabled={busy}
                value={model}
                onChange={(e) => setModel(e.target.value)}
              />
            </Field>
            <Field>
              <FieldLabel htmlFor="model-revision">{t("models.revision")}</FieldLabel>
              <Input required id="model-revision" disabled={busy} value={revision} onChange={(e) => setRevision(e.target.value)} />
            </Field>
            <Field>
              <FieldLabel htmlFor="model-repo">{t("models.repository")}</FieldLabel>
              <Input
                required
                id="model-repo"
                maxLength={255}
                aria-invalid={!valid}
                value={repo}
                disabled={busy}
                onChange={(e) => {
                  setRepo(e.target.value);
                  select("");
                }}
              />
            </Field>
            <div className="col-span-full flex flex-wrap items-center gap-3">
              <Button type="submit" disabled={!valid || busy || !current || !model.trim() || !revision.trim()}>
                {t("models.start")}
              </Button>
              {job?.state === "running" && (
                <Button type="button" variant="outline" disabled={cancel.isPending} onClick={() => cancel.mutate(job.id)}>
                  {t("models.cancelSync")}
                </Button>
              )}
              <span className="text-sm text-muted-foreground">
                {current
                  ? (current.authenticated ? t("models.server") : t("models.anonymous")) + " · " + current.endpoint
                  : sources.isSuccess
                    ? t("models.setup")
                    : ""}
              </span>
            </div>
          </form>
          {job && (
            <div role="status" className="flex flex-wrap gap-3 items-center text-sm">
              <Badge variant={job.state === "failed" ? "destructive" : "secondary"}>{t(`models.${job.state}`)}</Badge>
              {job.request.model} · {job.completed}/{job.total} {t("models.files")} · {bytes(job.bytes)}
              {job.error}
              {job.state === "completed" && job.snapshot && job.request.repository === repo && (
                <Button variant="outline" size="sm" onClick={() => select(job.snapshot!)}>
                  {t("models.reviewAction")}
                </Button>
              )}
            </div>
          )}
          {error && (
            <Alert role="alert" variant="destructive">
              <AlertTitle>{t("models.unavailable")}</AlertTitle>
              <AlertDescription>{error.message}</AlertDescription>
              {progress.isError && <Button onClick={() => void progress.refetch()}>{t("models.refresh")}</Button>}
            </Alert>
          )}
        </CardContent>
      </Card>
      <div className="grid gap-4 items-start xl:grid-cols-2">
        <Card>
          <CardHeader>
            <CardTitle>
              {t("models.versions")} · {repo}
            </CardTitle>
            <CardDescription>{t("models.privacy")}</CardDescription>
          </CardHeader>
          <CardContent className="flex flex-col gap-2">
            {!valid ? (
              <p>{t("models.invalid")}</p>
            ) : catalog.isError ? (
              <ErrorState error={catalog.error} onRetry={() => void catalog.refetch()} />
            ) : catalog.isPending ? (
              <Loading />
            ) : catalog.data.length === 0 ? (
              <p className="text-sm text-muted-foreground">{t("models.empty")}</p>
            ) : (
              catalog.data.map((m) => (
                <button
                  key={m.id}
                  type="button"
                  aria-pressed={selected === m.id}
                  onClick={() => select(m.id)}
                  className="text-left rounded-lg border p-3 hover:bg-muted aria-pressed:border-primary"
                >
                  <span className="flex justify-between gap-2">
                    <strong className="break-all">{m.model}</strong>
                    <Badge variant={m.state === "revoked" ? "destructive" : "secondary"}>{t(`models.${m.state}`)}</Badge>
                  </span>
                  <span className="text-muted-foreground text-sm">
                    {m.commit.slice(0, 12)} · {m.files} {t("models.files")} · {bytes(m.bytes)} · {new Date(m.created).toLocaleString()}
                  </span>
                </button>
              ))
            )}
          </CardContent>
        </Card>
        {selected && <Review key={selected} id={selected} />}
      </div>
    </section>
  );
}

function Review({ id }: { id: string }) {
  const { t } = useI18n();
  const qc = useQueryClient();
  const version = useQuery({ queryKey: ["model-version", id], queryFn: () => models.snapshot(id) });
  const [confirm, setConfirm] = useState(false);
  const save = useMutation({
    mutationFn: (state: "released" | "revoked") => models.decide(id, version.data!.sha256, version.data!.decisions.length, state),
    onSuccess: async () => {
      setConfirm(false);
      await Promise.all([version.refetch(), qc.invalidateQueries({ queryKey: ["model-catalog"] })]);
    },
  });
  if (version.isError) return <ErrorState error={version.error} onRetry={() => void version.refetch()} />;
  if (version.isPending) return <Loading />;
  const s = version.data;
  const action = s.state === "released" ? "Revoke" : "Release";
  return (
    <Card>
      <CardHeader>
        <CardTitle>{s.manifest.model}</CardTitle>
        <CardDescription className="break-all">
          {s.manifest.endpoint} · {s.manifest.commit}
        </CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-3 text-sm">
        <div>
          {[
            s.metadata.architecture,
            s.metadata.dtype,
            s.metadata.quantization,
            s.metadata.license,
            t("models.weights") + " · " + s.metadata.weights,
            s.metadata.tensorElements.toLocaleString() + " " + t("models.elements"),
          ]
            .filter(Boolean)
            .join(" · ")}
        </div>
        <div>
          {t("models.importedBy")} · {s.imported_by}
        </div>
        <div>
          Manifest SHA-256 <code className="block break-all">{s.sha256}</code>
        </div>
        <div>
          {t("models.checks")} · {s.metadata.scan} · {s.evidence.length} {t("models.reports")}
        </div>
        {s.evidence.map((e) => (
          <span className="break-all" key={e.actor + e.profile + e.report_sha256}>
            {e.profile} · {e.actor} · {e.report_sha256}
          </span>
        ))}
        <details>
          <summary className="cursor-pointer">
            {t("models.hashes")} ({s.manifest.files.length})
          </summary>
          <ul className="max-h-64 overflow-auto">
            {s.manifest.files.map((f) => (
              <li className="border-b py-2 break-all" key={f.path}>
                {f.path} · {bytes(f.size)}
                <code className="block text-xs">{f.sha256}</code>
              </li>
            ))}
          </ul>
        </details>
        {s.decisions.map((d) => (
          <span key={d.at}>
            {t(`models.${d.state}`)} · {d.actor} · {new Date(d.at).toLocaleString()}
          </span>
        ))}
        {s.state === "released" && (
          <code className="break-all">
            HF_ENDPOINT={location.origin}
            {apiBase()}/huggingface/{s.repository}
            <br />
            hf download {s.manifest.model} --revision {s.manifest.commit}
          </code>
        )}
        {save.isError && <p role="alert">{save.error.message}</p>}
        {confirm ? (
          <div className="flex flex-wrap items-center gap-2">
            <p>{action === "Release" ? t("models.releaseText") : t("models.revokeText")}</p>
            <Button disabled={save.isPending} onClick={() => save.mutate(s.state === "released" ? "revoked" : "released")}>
              {action === "Release" ? t("models.confirmRelease") : t("models.confirmRevoke")}
            </Button>
            <Button variant="outline" disabled={save.isPending} onClick={() => setConfirm(false)}>
              {t("models.cancel")}
            </Button>
          </div>
        ) : (
          <Button disabled={save.isPending} variant={action === "Release" ? "default" : "destructive"} onClick={() => setConfirm(true)}>
            {action === "Release" ? t("models.release") : t("models.revoke")}
          </Button>
        )}
      </CardContent>
    </Card>
  );
}
