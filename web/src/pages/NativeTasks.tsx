import { useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Badge } from "@indentia/ui/primitives/badge";
import { Table, TableHeader, TableHead, TableBody, TableCell, TableRow } from "@indentia/ui/primitives/table";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { MetadataPanel } from "@indentia/ui/ops/data";
import { BookOpenCheck, ListChecks, FileSearch, History, Play, RefreshCw, ShieldCheck, Terminal } from "lucide-react";
import { registry, type ReportKind, type ReportRequest } from "../api/native";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";

const kinds = {
  applications: ["Affected applications", "Getroffen applicaties"],
  licenses: ["Licenses", "Licenties"],
  rejected: ["Rejected images", "Afgekeurde images"],
  rebuilds: ["Rebuilds", "Opnieuw bouwen"],
  suppliers: ["Suppliers", "Leveranciers"],
} satisfies Record<ReportKind, string[]>;
const digest = "[a-f0-9]{64}";
const taskPath = "/admin/jobs";

function Pager({ offset, set, more }: { offset: number; set: (n: number) => void; more: boolean }) {
  const nl = useI18n().locale === "nl";
  if (!offset && !more) return null;
  return (
    <div className="ar-line">
      <Button variant="outline" disabled={!offset} onClick={() => set(offset - 25)}>
        {nl ? "Vorige" : "Previous"}
      </Button>
      <Button variant="outline" disabled={!more} onClick={() => set(offset + 25)}>
        {nl ? "Volgende" : "Next"}
      </Button>
    </div>
  );
}

function useQueue() {
  const navigate = useNavigate();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: registry.enqueue,
    retry: false,
    onSuccess: ({ id }) => {
      void qc.invalidateQueries({ queryKey: ["native-jobs"] });
      navigate(taskPath + "?id=" + encodeURIComponent(id));
    },
  });
}

export function SupplyChain() {
  const nl = useI18n().locale === "nl";
  const [offset, setOffset] = useState(0);
  const [selected, setRevision] = useState<string>();
  const [kind, choose] = useState<ReportKind>("applications");
  const [issue, setIssue] = useState("");
  const allowIssue = !["licenses", "rejected"].includes(kind);
  const revisions = useQuery({
    queryKey: ["native-revisions", offset],
    queryFn: () => registry.revisions(offset),
    staleTime: 0,
  });
  const revision =
    selected ??
    (revisions.data?.items.length === 1 && offset === 0 && !revisions.data.more ? revisions.data.items[0] : "");
  const [query, run] = useState<ReportRequest>();
  const report = useQuery({
    queryKey: ["native-report", query],
    enabled: !!query,
    queryFn: () => registry.report(query!),
  });
  const queue = useQueue();
  const columns = Array.from(new Set(report.data?.rows.flatMap((row) => Object.keys(row))));
  return (
    <section className="ar-stack">
      <PageHeading
        icon={<ShieldCheck />}
        title={nl ? "Toeleveringsketen" : "Supply chain"}
        description={
          nl
            ? "Onderzoek een gepubliceerde inventaris en de impact van bekende bevindingen."
            : "Inspect a published inventory and the impact of recorded findings."
        }
        actions={
          <Button variant="outline" asChild>
            <Link to={taskPath}>
              <ListChecks />
              {nl ? "Taken" : "Jobs"}
            </Link>
          </Button>
        }
      />
      <FormSectionCard title={nl ? "Rapport samenstellen" : "Create report"} icon={FileSearch}>
        <form
          className="ar-form"
          onSubmit={(e) => {
            e.preventDefault();
            const inputs = { revision, kind, ...(allowIssue && issue.trim() ? { issue: issue.trim() } : {}) };
            if ((e.nativeEvent as SubmitEvent).submitter?.id === "queue-report") queue.mutate(inputs);
            else if (JSON.stringify(query) === JSON.stringify(inputs)) void report.refetch();
            else run(inputs);
          }}
        >
          <label>
            {nl ? "Inventarisrevisie" : "Inventory revision"}
            <Input
              required
              pattern={digest}
              value={revision}
              onChange={(e) => {
                setRevision(e.target.value.trim());
                run(undefined);
              }}
              placeholder="SHA-256"
              list="known-revisions"
            />
          </label>
          <datalist id="known-revisions">
            {revisions.data?.items.map((r) => (
              <option key={r} value={r} />
            ))}
          </datalist>
          {revisions.isError ? (
            <ErrorState error={revisions.error} />
          ) : (
            revisions.data && (
              <>
                <div className="flex flex-wrap gap-2">
                  {revisions.data.items.map((r) => (
                    <Button
                      type="button"
                      key={r}
                      title={r}
                      variant={revision === r ? "secondary" : "outline"}
                      size="sm"
                      onClick={() => {
                        setRevision(r);
                        run(undefined);
                      }}
                    >
                      <BookOpenCheck />
                      {r.slice(0, 12)}…
                    </Button>
                  ))}
                  {!revisions.data.items.length && (
                    <p>{nl ? "Geen gepubliceerde revisies" : "No published revisions"}</p>
                  )}
                </div>
                <Pager offset={offset} set={setOffset} more={revisions.data.more} />
              </>
            )
          )}
          <div className="grid gap-3 md:grid-cols-2">
            <label>
              {nl ? "Rapport" : "Report"}
              <NativeSelect
                value={kind}
                onChange={(e) => {
                  choose(e.target.value as ReportKind);
                  run(undefined);
                }}
              >
                {(Object.keys(kinds) as ReportKind[]).map((k) => (
                  <NativeSelectOption value={k} key={k}>
                    {kinds[k][nl ? 1 : 0]}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </label>
            {allowIssue && (
              <label>
                {nl ? "Bevinding (optioneel)" : "Issue (optional)"}
                <Input
                  value={issue}
                  maxLength={256}
                  placeholder="CVE-2021-44228"
                  onChange={(e) => {
                    setIssue(e.target.value);
                    run(undefined);
                  }}
                />
              </label>
            )}
          </div>
          <div className="flex flex-wrap gap-2">
            <Button type="submit" disabled={report.isFetching || !revision}>
              <Play />
              {nl ? "Rapport tonen" : "View report"}
            </Button>
            <Button type="submit" id="queue-report" disabled={queue.isPending || !revision} variant="outline">
              <History />
              {nl ? "In wachtrij" : "Queue report"}
            </Button>
          </div>
          {queue.isError && <ErrorState error={queue.error} />}
        </form>
      </FormSectionCard>
      {query &&
        (report.isPending ? (
          <Loading />
        ) : report.isError ? (
          <ErrorState error={report.error} onRetry={() => void report.refetch()} />
        ) : (
          <div className="ar-box ar-pad">
            <div className="ar-line">
              <h2>
                {kinds[query.kind][nl ? 1 : 0]} {query.issue}
              </h2>
              <Badge variant="secondary">
                {report.data.rows.length} {nl ? "resultaten" : "results"}
              </Badge>
            </div>
            <p className="break-all">
              {report.data.capturedAt} · {report.data.revision}
            </p>
            {columns.length > 0 && (
              <Table>
                <TableHeader>
                  <TableRow>
                    {columns.map((c) => (
                      <TableHead key={c}>{c}</TableHead>
                    ))}
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {report.data.rows.map((row, i) => (
                    <TableRow key={i}>
                      {columns.map((c) => (
                        <TableCell key={c} className="max-w-sm whitespace-normal break-all">
                          {typeof row[c] === "object" ? (
                            <details>
                              <summary>Details</summary>
                              <pre className="whitespace-pre-wrap">{JSON.stringify(row[c], null, 2)}</pre>
                            </details>
                          ) : (
                            String(row[c] ?? "—")
                          )}
                        </TableCell>
                      ))}
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            )}
          </div>
        ))}
    </section>
  );
}

function JobDetails({ id }: { id: string }) {
  const nl = useI18n().locale === "nl";
  const job = useQuery({
    queryKey: ["native-job", id],
    queryFn: () => registry.job(id),
    refetchInterval: ({ state }) => (["pending", "running"].includes(state.data?.state ?? "") ? 1800 : false),
  });
  if (job.isPending) return <Loading />;
  if (job.isError) return <ErrorState error={job.error} onRetry={() => void job.refetch()} />;
  const data = job.data;
  return (
    <div className="ar-stack">
      <MetadataPanel
        sections={[
          {
            title: nl ? "Taakdetails" : "Job details",
            icon: <Terminal />,
            fields: [
              { label: "ID", value: id, copyable: true },
              {
                label: "Status",
                value: <Badge variant={data.state === "failed" ? "destructive" : "secondary"}>{data.state}</Badge>,
              },
              { label: nl ? "Pogingen" : "Attempts", value: data.attempts },
              ...Object.entries(data.task ?? {}).map(([k, v]) => ({
                label: k,
                value: String(v),
                copyable: k === "sha256" || k === "revision",
              })),
            ],
          },
        ]}
      />
      {data.result && (
        <div className="ar-box ar-pad">
          <h2>{nl ? "Resultaat" : "Result"}</h2>
          {typeof data.result.verified === "boolean" && (
            <Badge variant={data.result.verified ? "secondary" : "destructive"}>
              {data.result.verified
                ? nl
                  ? "Integriteit bevestigd"
                  : "Integrity verified"
                : nl
                  ? "Integriteitscontrole mislukt"
                  : "Integrity check failed"}
            </Badge>
          )}
          <pre className="max-h-96 overflow-auto text-xs">{JSON.stringify(data.result, null, 2)}</pre>
        </div>
      )}
    </div>
  );
}

export function Jobs() {
  const nl = useI18n().locale === "nl";
  const [params, change] = useSearchParams();
  const id = params.get("id") ?? "";
  const [offset, setOffset] = useState(0);
  const jobs = useQuery({
    queryKey: ["native-jobs", offset],
    queryFn: () => registry.jobs(offset),
    refetchInterval: ({ state }) =>
      state.data?.items.some((j) => ["pending", "running"].includes(j.state)) ? 3000 : false,
  });
  const queue = useQueue();
  return (
    <section className="ar-stack">
      <PageHeading
        icon={<ListChecks />}
        title={nl ? "Taken" : "Jobs"}
        description={
          nl
            ? "Volg rapporten, integriteitscontroles en gepubliceerde inventarissen."
            : "Track reports, integrity checks and inventory publication."
        }
        actions={
          <Button variant="outline" onClick={() => void jobs.refetch()}>
            <RefreshCw />
            {nl ? "Vernieuwen" : "Refresh"}
          </Button>
        }
      />
      <div className="ar-native-cols">
        <div className="ar-stack">
          <FormSectionCard
            title={nl ? "Bestandstaak" : "File job"}
            icon={FileSearch}
            description={
              nl
                ? "Publiceer alleen een vrijgegeven JSON-inventaris. Een controle geeft geen bestanden vrij."
                : "Only publish a released JSON inventory. Checking a digest does not release a file."
            }
          >
            <form
              key={params.get("path")}
              className="ar-form"
              onSubmit={(e) => {
                e.preventDefault();
                const form = new FormData(e.currentTarget, (e.nativeEvent as SubmitEvent).submitter);
                queue.mutate({
                  kind: form.get("kind") === "publish" ? "publish" : "integrity",
                  repository: String(form.get("repository")),
                  path: String(form.get("path")),
                  sha256: String(form.get("sha256")),
                });
              }}
            >
              <div className="grid gap-3 md:grid-cols-2">
                <label>
                  Repository
                  <Input name="repository" required defaultValue={params.get("repository") ?? ""} />
                </label>
                <label>
                  {nl ? "Pad" : "Path"}
                  <Input name="path" required defaultValue={params.get("path") ?? ""} />
                </label>
              </div>
              <label>
                SHA-256
                <Input required pattern={digest} name="sha256" defaultValue={params.get("sha256") ?? ""} />
              </label>
              <div className="flex flex-wrap gap-2">
                <Button name="kind" value="integrity" type="submit" disabled={queue.isPending}>
                  <ShieldCheck />
                  {nl ? "Integriteit controleren" : "Verify integrity"}
                </Button>
                <Button name="kind" value="publish" variant="outline" type="submit" disabled={queue.isPending}>
                  {nl ? "Inventaris publiceren" : "Publish inventory"}
                </Button>
              </div>
              {queue.isError && <ErrorState error={queue.error} />}
            </form>
          </FormSectionCard>
          <div className="ar-box ar-pad">
            <h2>{nl ? "Wachtrij en historie" : "Queue and history"}</h2>
            {jobs.isPending ? (
              <Loading />
            ) : jobs.isError ? (
              <ErrorState error={jobs.error} />
            ) : (
              <>
                {!jobs.data.items.length ? (
                  <p>{nl ? "Nog geen taken" : "No jobs yet"}</p>
                ) : (
                  <Table>
                    <TableHeader>
                      <TableRow>
                        <TableHead>ID</TableHead>
                        <TableHead>Type</TableHead>
                        <TableHead>Status</TableHead>
                        <TableHead>{nl ? "Gestart" : "Created"}</TableHead>
                      </TableRow>
                    </TableHeader>
                    <TableBody>
                      {jobs.data.items.map((j) => (
                        <TableRow key={j.id}>
                          <TableCell>
                            <Button variant="link" title={j.id} onClick={() => change({ id: j.id })}>
                              {j.id.slice(0, 8)}
                            </Button>
                          </TableCell>
                          <TableCell>{j.kind ?? "—"}</TableCell>
                          <TableCell>
                            <Badge variant="outline">{j.state}</Badge>
                          </TableCell>
                          <TableCell>{j.createdAt ? new Date(j.createdAt).toLocaleString() : "—"}</TableCell>
                        </TableRow>
                      ))}
                    </TableBody>
                  </Table>
                )}
                <Pager offset={offset} set={setOffset} more={jobs.data.more} />
              </>
            )}
          </div>
        </div>
        <div className="ar-stack">
          <form
            className="ar-form ar-box ar-pad"
            onSubmit={(e) => {
              e.preventDefault();
              change({ id: String(new FormData(e.currentTarget).get("id")) });
            }}
          >
            <label>
              {nl ? "Taak-ID" : "Job ID"}
              <Input name="id" key={id} defaultValue={id} required placeholder="UUID" />
            </label>
            <Button variant="outline" type="submit">
              {nl ? "Taak openen" : "Open job"}
            </Button>
          </form>
          {id && <JobDetails id={id} />}
        </div>
      </div>
    </section>
  );
}
