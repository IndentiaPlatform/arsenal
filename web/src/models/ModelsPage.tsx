import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";
import { Link } from "react-router";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { useI18n } from "../i18n/i18n";
import { models, type Job } from "../api/models";
import { Boxes, Cpu, Download, FileCheck } from "lucide-react";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { encodePath } from "../api/http";
import { apiBase } from "../api/http";
import { ErrorState, Loading } from "../components/State";

const active = (job?: Job) => job?.state === "running" || job?.state === "publishing";
const bytes = (size: number) =>
  Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 2 }).format(size) + "B";

export function ModelsPage({
  admin = true,
  readable,
  writable = [],
}: {
  admin?: boolean;
  readable?: string[];
  writable?: string[];
}) {
  const { t, locale } = useI18n();
  const nl = locale === "nl";
  const [repo, setRepo] = useState(readable?.[0] ?? "models");
  const [source, setSource] = useState("");
  const [model, setModel] = useState("");
  const [revision, setRevision] = useState("main");
  const [selected, select] = useState("");
  const sources = useQuery({ queryKey: ["model-sources"], queryFn: models.sources, enabled: admin });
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
  const catalog = useQuery({
    queryKey: ["model-catalog", repo, job?.state],
    enabled: valid && (admin || !!readable?.includes(repo)),
    queryFn: () => models.catalog(repo),
  });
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
    <section className="flex flex-col gap-4 ar-models">
      <PageHeading
        icon={<Cpu />}
        title={admin ? t("nav.models") : nl ? "Modelcatalogus" : "Model catalog"}
        description={
          admin ? t("models.intro") : nl ? "Vrijgegeven modellen per repository." : "Released snapshots by repository."
        }
        actions={
          admin ? (
            <Button asChild variant="outline" size="sm">
              <Link to="/models">
                <Boxes />
                {nl ? "Open modellen" : "Open models"}
              </Link>
            </Button>
          ) : undefined
        }
      />
      {!admin &&
        (!readable?.length ? (
          <div className="ar-blank">{nl ? "Geen leestoegang tot repositories" : "No readable repositories"}</div>
        ) : (
          <label>
            Repository
            <NativeSelect
              value={repo}
              onChange={(e) => {
                select("");
                setRepo(e.target.value);
              }}
            >
              {readable.map((r) => (
                <NativeSelectOption key={r} value={r}>
                  {r}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </label>
        ))}
      {admin && (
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
                <Input
                  required
                  id="model-revision"
                  disabled={busy}
                  value={revision}
                  onChange={(e) => setRevision(e.target.value)}
                />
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
                  <Button
                    type="button"
                    variant="outline"
                    disabled={cancel.isPending}
                    onClick={() => cancel.mutate(job.id)}
                  >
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
      )}
      {(admin || !!readable?.length) && (
        <div className="ar-model-grid" data-selected={!!selected}>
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
                      <Badge variant={m.state === "revoked" ? "destructive" : "secondary"}>
                        {t(`models.${m.state}`)}
                      </Badge>
                    </span>
                    <span className="text-muted-foreground text-sm">
                      {m.commit.slice(0, 12)} · {m.files} {t("models.files")} · {bytes(m.bytes)} ·{" "}
                      {new Date(m.created).toLocaleString()}
                    </span>
                  </button>
                ))
              )}
            </CardContent>
          </Card>
          {selected && <Review key={selected} id={selected} admin={admin} write={admin || writable.includes(repo)} />}
        </div>
      )}
    </section>
  );
}

function Review({ id, admin, write }: { id: string; admin: boolean; write: boolean }) {
  const { t, locale } = useI18n();
  const nl = locale === "nl";
  const qc = useQueryClient();
  const version = useQuery({ queryKey: ["model-version", id], queryFn: () => models.snapshot(id) });
  const [confirm, setConfirm] = useState(false);
  const proof = useMutation({
    mutationFn: (form: FormData) =>
      models.evidence(id, version.data!.sha256, String(form.get("profile")), String(form.get("report"))),
    onSuccess: () => version.refetch(),
  });
  const save = useMutation({
    mutationFn: (state: "released" | "revoked") =>
      models.decide(id, version.data!.sha256, version.data!.decisions.length, state),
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
                {s.state === "released" ? (
                  <a
                    className="underline"
                    download
                    href={
                      apiBase() +
                      "/huggingface/" +
                      encodeURIComponent(s.repository) +
                      "/" +
                      encodePath(s.manifest.model) +
                      "/resolve/" +
                      encodeURIComponent(s.manifest.commit) +
                      "/" +
                      encodePath(f.path)
                    }
                  >
                    {f.path}
                  </a>
                ) : (
                  f.path
                )}{" "}
                · {bytes(f.size)}
                <code className="block text-xs">{f.sha256}</code>
              </li>
            ))}
          </ul>
        </details>
        <Button variant="outline" asChild>
          <a
            href={apiBase() + "/api/v1/models/snapshots/" + encodeURIComponent(id) + "/manifest"}
            download={id + ".json"}
          >
            <Download />
            Manifest JSON
          </a>
        </Button>
        {write && (
          <details>
            <summary className="cursor-pointer">{nl ? "Rapport koppelen" : "Attach report"}</summary>
            <FormSectionCard
              icon={FileCheck}
              title={nl ? "Rapportbewijs" : "Report evidence"}
              description={nl ? "Alleen de hash wordt opgeslagen." : "Only the digest is stored."}
            >
              <form
                className="ar-form"
                onSubmit={(e) => {
                  e.preventDefault();
                  proof.mutate(new FormData(e.currentTarget));
                }}
                onChange={() => {
                  if (!proof.isPending) proof.reset();
                }}
              >
                <label>
                  {nl ? "Profiel" : "Profile"}
                  <Input name="profile" required pattern="[a-zA-Z0-9][a-zA-Z0-9._\-]{0,254}" />
                </label>
                <label>
                  {nl ? "SHA-256 van rapport" : "Report SHA-256"}
                  <Input name="report" required pattern="[a-f0-9]{64}" />
                </label>
                <Button type="submit" disabled={proof.isPending || proof.isSuccess}>
                  {nl ? "Bewijs toevoegen" : "Add evidence"}
                </Button>
                {proof.isError && <ErrorState error={proof.error} />}
                {proof.isSuccess && <p role="status">{nl ? "Gekoppeld" : "Evidence attached"}</p>}
              </form>
            </FormSectionCard>
          </details>
        )}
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
        {admin &&
          (confirm ? (
            <div className="flex flex-wrap items-center gap-2">
              <p>{action === "Release" ? t("models.releaseText") : t("models.revokeText")}</p>
              <Button
                disabled={save.isPending}
                onClick={() => save.mutate(s.state === "released" ? "revoked" : "released")}
              >
                {action === "Release" ? t("models.confirmRelease") : t("models.confirmRevoke")}
              </Button>
              <Button variant="outline" disabled={save.isPending} onClick={() => setConfirm(false)}>
                {t("models.cancel")}
              </Button>
            </div>
          ) : (
            <Button
              disabled={save.isPending}
              variant={action === "Release" ? "default" : "destructive"}
              onClick={() => setConfirm(true)}
            >
              {action === "Release" ? t("models.release") : t("models.revoke")}
            </Button>
          ))}
      </CardContent>
    </Card>
  );
}
