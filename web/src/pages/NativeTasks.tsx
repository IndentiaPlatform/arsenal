import { useDeferredValue, useState } from "react";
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
import { BookOpenCheck, ListChecks, FileSearch, History, Play, RefreshCw, Search, ShieldCheck, Terminal } from "lucide-react";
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
            <NativeSelect
              required
              value={revision}
              disabled={revisions.isPending}
              onChange={(e) => {
                setRevision(e.target.value);
                run(undefined);
              }}
            >
              <option value="">
                {revisions.isPending
                  ? nl
                    ? "Revisies laden…"
                    : "Loading revisions…"
                  : revisions.data?.items.length
                    ? nl
                      ? "Kies een gepubliceerde revisie"
                      : "Choose a published revision"
                    : nl
                      ? "Geen gepubliceerde revisies"
                      : "No published revisions"}
              </option>
              {revision && !revisions.data?.items.includes(revision) ? (
                <option value={revision}>{revision.slice(0, 16)}…</option>
              ) : null}
              {revisions.data?.items.map((r) => (
                <option key={r} value={r}>
                  {r}
                </option>
              ))}
            </NativeSelect>
          </label>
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

type JobFile = { repository: string; path: string; sha256: string };

export function Jobs() {
  const nl = useI18n().locale === "nl";
  const [params, change] = useSearchParams();
  const id = params.get("id") ?? "";
  const paramRepo = params.get("repository") ?? "";
  const paramPath = params.get("path") ?? "";
  const paramSha = params.get("sha256") ?? "";
  const [offset, setOffset] = useState(0);
  const [file, setFile] = useState<JobFile | null>(() =>
    paramRepo && paramPath && paramSha ? { repository: paramRepo, path: paramPath, sha256: paramSha } : null,
  );
  const [fileTerm, setFileTerm] = useState("");
  const fileQuery = useDeferredValue(fileTerm.trim());
  const fileSearch = useQuery({
    queryKey: ["native-file-search", fileQuery],
    queryFn: () => registry.search(fileQuery),
    enabled: fileQuery.length >= 2,
    retry: false,
  });
  const fileHits = (fileSearch.data?.items ?? []).filter((f) => f.sha256);
  const selectedIndex = file
    ? fileHits.findIndex((f) => f.repository === file.repository && f.path === file.path && f.sha256 === file.sha256)
    : -1;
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
              className="ar-form"
              onSubmit={(e) => {
                e.preventDefault();
                if (!file || queue.isPending) return;
                const submitter = (e.nativeEvent as SubmitEvent).submitter as HTMLButtonElement | null;
                queue.mutate({
                  kind: submitter?.value === "publish" ? "publish" : "integrity",
                  repository: file.repository,
                  path: file.path,
                  sha256: file.sha256,
                });
              }}
            >
              <label>
                {nl ? "Bestand zoeken" : "Find file"}
                <Input
                  value={fileTerm}
                  onChange={(e) => setFileTerm(e.target.value)}
                  placeholder={nl ? "Bestandsnaam, pad of SHA-256…" : "File name, path or SHA-256…"}
                  autoComplete="off"
                />
                <span className="ar-caption flex items-center gap-1">
                  <Search className="size-3" />
                  {nl
                    ? "Zoek en kies een vrijgegeven bestand; de repository, het pad en de digest worden automatisch ingevuld."
                    : "Search and pick a released file; repository, path and digest are filled automatically."}
                </span>
              </label>
              {fileSearch.isError ? <ErrorState error={fileSearch.error} /> : null}
              {fileQuery.length >= 2 && fileSearch.isPending ? (
                <p role="status">{nl ? "Bestanden zoeken…" : "Searching files…"}</p>
              ) : null}
              {fileQuery.length >= 2 && fileSearch.isSuccess && fileHits.length === 0 ? (
                <p className="text-sm text-muted-foreground">
                  {nl ? "Geen vrijgegeven bestanden gevonden." : "No released files found."}
                </p>
              ) : null}
              {fileHits.length > 0 ? (
                <label>
                  {nl ? "Gevonden bestand" : "Matching file"}
                  <NativeSelect
                    value={selectedIndex >= 0 ? String(selectedIndex) : ""}
                    onChange={(e) => {
                      const index = Number(e.target.value);
                      const hit = Number.isInteger(index) ? fileHits[index] : undefined;
                      setFile(hit ? { repository: hit.repository, path: hit.path, sha256: hit.sha256 } : null);
                    }}
                  >
                    <option value="">{nl ? "Kies een bestand" : "Choose a file"}</option>
                    {fileHits.map((f, i) => (
                      <option key={`${f.repository}/${f.path}/${f.sha256}`} value={String(i)}>
                        {f.repository} · {f.path}
                      </option>
                    ))}
                  </NativeSelect>
                </label>
              ) : null}
              {file ? (
                <div className="rounded-md border bg-muted/40 px-3 py-2 text-xs">
                  <div className="font-medium break-all">
                    {file.repository} · {file.path}
                  </div>
                  <div className="font-mono text-muted-foreground break-all">SHA-256 {file.sha256}</div>
                </div>
              ) : (
                <p className="text-sm text-muted-foreground">
                  {nl ? "Kies eerst een bestand uit de zoekresultaten." : "Choose a file from the search results first."}
                </p>
              )}
              <div className="flex flex-wrap gap-2">
                <Button name="kind" value="integrity" type="submit" disabled={queue.isPending || !file}>
                  <ShieldCheck />
                  {nl ? "Integriteit controleren" : "Verify integrity"}
                </Button>
                <Button name="kind" value="publish" variant="outline" type="submit" disabled={queue.isPending || !file}>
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
          <div className="ar-form ar-box ar-pad">
            <label>
              {nl ? "Taak openen" : "Open job"}
              <NativeSelect
                value={id}
                onChange={(e) => change(e.target.value ? { id: e.target.value } : {})}
              >
                <option value="">{nl ? "Kies een taak" : "Choose a job"}</option>
                {id && !(jobs.data?.items ?? []).some((j) => j.id === id) ? (
                  <option value={id}>{id.slice(0, 12)}…</option>
                ) : null}
                {(jobs.data?.items ?? []).map((j) => (
                  <option key={j.id} value={j.id}>
                    {j.id.slice(0, 8)}… · {j.kind ?? "job"} · {j.state}
                  </option>
                ))}
              </NativeSelect>
            </label>
          </div>
          {id && <JobDetails id={id} />}
        </div>
      </div>
    </section>
  );
}
