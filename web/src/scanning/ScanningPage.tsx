import { useState, type FormEvent, type ReactNode } from "react";
import { Link, useParams } from "react-router";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Download, FileSearch, Pencil, Plus, RefreshCw, Trash2 } from "lucide-react";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Dialog, DialogTitle, DialogDescription, DialogContent } from "@indentia/ui/primitives/dialog";
import { useProjectScope, withScope } from "../app/scope";
import { type Policy, type Watch, pageSize, reportKinds, scanning as api } from "../api/scanning";
import { ErrorState, Loading } from "../components/State";
import { RuleEditor } from "./RuleEditor";
import { useI18n } from "../i18n/i18n";

const tabs = {
  scans: ["Scans", "Scans"],
  violations: ["Violations", "Overtredingen"],
  policies: ["Policies", "Beleid"],
  watches: ["Watches", "Bewaking"],
  exceptions: ["Ignore rules", "Uitzonderingen"],
  sbom: ["SBOM", "SBOM"],
  reports: ["Reports", "Rapporten"],
  curation: ["Curation", "Curatie"],
};
type Tab = keyof typeof tabs;
const base = "/admin/scanning";
const uuid = "[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}";
type Action = {
  label: string;
  content?: ReactNode;
  detail?: string;
  danger?: boolean;
  run?: (get: (name: string) => string) => Promise<unknown>;
};
type Grid = { columns: string[]; rows: ReactNode[][]; more?: boolean; total?: number };

function download(body: Blob, name: string) {
  const link = document.createElement("a");
  link.href = URL.createObjectURL(body);
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 1000);
}
export function ScanningPage() {
  const { locale, t } = useI18n();
  const [project] = useProjectScope();
  const tab = useParams()["*"] || "scans";
  const active = Object.hasOwn(tabs, tab) ? (tab as Tab) : "scans";
  const nl = locale === "nl";
  return (
    <section className="ar-stack">
      <PageHeading
        title={t("nav.scanning")}
        description={
          nl
            ? "Onderzoek bevindingen en bepaal welk beleid geldt voor je artifacts."
            : "Investigate findings and manage the policies applied to artifacts."
        }
      />
      <nav className="ar-tabs" aria-label={t("nav.scanning")}>
        {Object.entries(tabs).map(([id, title]) => (
          <Link key={id} aria-current={active === id ? "page" : undefined} to={withScope(base + "/" + id, project)}>
            {title[nl ? 1 : 0]}
          </Link>
        ))}
      </nav>
      <Panel key={JSON.stringify([active, project, locale])} tab={active} project={project} />
    </section>
  );
}

function Panel({ tab, project }: { tab: Tab; project?: string }) {
  const client = useQueryClient();
  const nl = useI18n().locale === "nl";
  const tr = (en: string, n: string) => (nl ? n : en);
  const [page, setPage] = useState(1);
  const [filter, setFilter] = useState("");
  const [scan, setScan] = useState<{ id: string; name: string; page: number }>();
  const [dialog, open] = useState<Action>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const specific = ["watches", "policies"].includes(tab);
  const scope = specific && project ? project : tr("Instance-wide", "Hele instantie");
  const show = (action: Action) => {
    setError("");
    setNotice("");
    open(action);
  };
  const inspect = (name: string, item: unknown) => (
    <Button
      size="sm"
      variant="ghost"
      onClick={() =>
        show({
          label: name,
          content: <pre className="text-xs whitespace-pre-wrap break-all">{JSON.stringify(item, null, 2)}</pre>,
        })
      }
    >
      {tr("Details", "Details")}
    </Button>
  );
  const remove = (name: string, run: () => Promise<unknown>) => (
    <Button
      size="sm"
      variant="ghost"
      aria-label={tr("Delete ", "Verwijder ") + name}
      onClick={() => show({ label: tr("Delete", "Verwijderen"), detail: name, danger: true, run })}
    >
      <Trash2 />
    </Button>
  );
  const expiry = (
    <label>
      {tr("Expires", "Verloopt")}
      <Input type="datetime-local" name="expires" required />
    </label>
  );
  const reason = (
    <label>
      {tr("Reason", "Reden")}
      <Input name="reason" required pattern=".*\S.*" />
    </label>
  );
  function edit(doc?: Policy | Watch) {
    const policy = tab === "policies";
    const original = doc && ("name" in doc ? doc.name : doc.general_data.name);
    show({
      label: tr(doc ? "Edit" : "Create", doc ? "Bewerken" : "Aanmaken") + " · " + tabs[tab][nl ? 1 : 0],
      content: <RuleEditor policy={policy} doc={doc} project={project} />,
      run: async (get) => {
        let value;
        try {
          value = JSON.parse(get("json"));
        } catch {
          throw new Error(tr("Invalid JSON.", "Ongeldige JSON."));
        }
        const name = policy ? value?.name : value?.general_data?.name;
        if (typeof name !== "string" || !name.trim() || (original && name !== original))
          throw new Error(
            tr(
              "Enter a name. Existing names cannot be changed.",
              "Vul een naam in. Bestaande namen kunnen niet worden gewijzigd.",
            ),
          );
        if (policy) {
          if (!Array.isArray(value.rules) || !value.rules.length || !value.type)
            throw new Error(tr("Specify type and rules.", "Geef type en regels op."));
          return original ? api.updatePolicy(value, project) : api.createPolicy(value, project);
        }
        if (!Array.isArray(value.project_resources?.resources) || !Array.isArray(value.assigned_policies))
          throw new Error(tr("Specify resources and policies.", "Geef bronnen en beleid op."));
        return original ? api.updateWatch(value, project) : api.createWatch(value, project);
      },
    });
  }
  const action = () => {
    if (specific) return edit();
    if (tab === "reports")
      return show({
        label: tr("New report", "Nieuw rapport"),
        content: (
          <>
            <label>
              {tr("Name", "Naam")}
              <Input name="name" required pattern="[a-zA-Z0-9._\-]+" />
            </label>
            <label>
              Type
              <select name="kind">
                {reportKinds.map((k, i) => (
                  <option key={k} value={k}>
                    {
                      [
                        tr("Vulnerabilities", "Kwetsbaarheden"),
                        tr("Licenses", "Licenties"),
                        tr("Operational risks", "Operationele risico’s"),
                        tr("Violations", "Overtredingen"),
                      ][i]
                    }
                  </option>
                ))}
              </select>
            </label>
            <label>
              Repository
              <Input required name="repo" pattern=".*\S.*" placeholder="libs-release-local" />
            </label>
          </>
        ),
        run: async (get) => {
          const kind = reportKinds.find((k) => k === get("kind"));
          if (!kind) throw new Error("Invalid report type");
          const r = await api.report(kind, get("name"), get("repo"));
          return tr("Report submitted", "Rapport aangevraagd") + " · " + r.report_id;
        },
      });

    if (tab === "exceptions")
      return show({
        label: tr("Ignore a CVE", "CVE negeren"),
        content: (
          <>
            <label>
              CVE
              <Input name="cve" placeholder="CVE-2025-1234" required pattern="CVE-[0-9]{4}-[0-9]{4,}" />
            </label>
            <label>
              {tr("Project key", "Projectsleutel")}
              <Input name="project" defaultValue={project} required pattern=".*\S.*" />
            </label>
            {reason}
            {expiry}
          </>
        ),
        run: (get) =>
          api.except({
            notes: get("reason"),
            expires_at: new Date(get("expires")).toISOString(),
            ignore_filters: { cves: [get("cve")], projects: [get("project")] },
          }),
      });
    const bill = tab === "sbom";
    show({
      label: bill ? tr("Generate SBOM", "SBOM genereren") : tr("Start scan", "Scan starten"),
      content: (
        <>
          {bill ? (
            <label>
              {tr("Format", "Formaat")}
              <select name="format">
                <option value="cyclonedx">CycloneDX</option>
                <option value="spdx">SPDX</option>
              </select>
            </label>
          ) : (
            <label>
              {tr("Target", "Doel")}
              <select name="target">
                <option value="artifact">Artifact</option>
                <option value="repository">Repository</option>
              </select>
            </label>
          )}
          <label>
            UUID
            <Input name="id" required pattern={uuid} />
          </label>
        </>
      ),
      run: async (get) => {
        if (bill) return api.generate(get("id"), get("format"));
        const res = await api.start(
          get("target") === "artifact" ? { artifact_id: get("id") } : { repository_id: get("id") },
        );
        return res.message + " · " + tr("Queued", "In wachtrij") + " " + res.artifacts_queued;
      },
    });
  };
  const submit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (busy || !dialog?.run) return;
    const form = new FormData(e.currentTarget);
    setError("");
    setBusy(true);
    try {
      const answer = await dialog.run((k) => String(form.get(k) ?? "").trim());
      open(undefined);
      setNotice(typeof answer === "string" ? answer : tr("Request completed.", "Verzoek uitgevoerd."));
      await client.invalidateQueries({ queryKey: ["scanning"] });
    } catch (err) {
      setError(err instanceof Error ? err.message : tr("Request failed.", "Verzoek mislukt."));
    } finally {
      setBusy(false);
    }
  };
  // Keep data, never JSX or handlers bound to a previous mount, in the cache.
  const grid = useQuery({
    queryKey: ["scanning", tab, project, filter, scan?.id, page, nl],
    retry: false,
    enabled: tab !== "curation" || !!filter,
    queryFn: async () => {
      if (scan) return { kind: "findings" as const, data: await api.findings(scan.id, page) };
      switch (tab) {
        case "scans":
          return { kind: tab, data: await api.scans(page) };
        case "violations":
          return { kind: tab, data: await api.violations(page, filter || undefined) };
        case "reports":
          return { kind: tab, data: await api.reports(page) };
        case "sbom":
          return { kind: tab, data: await api.bills() };
        case "policies":
          return { kind: tab, data: await api.policies(project) };
        case "watches":
          return { kind: tab, data: await api.watches(project) };
        case "exceptions":
          return { kind: tab, data: await api.exceptions(page) };
        case "curation":
          return { kind: tab, data: await api.staged(filter, page) };
      }
    },
    select: ({ kind, data }): Grid => {
      const status = tr("Status", "Status");
      const severity = tr("Severity", "Ernst");
      const name = tr("Name", "Naam");
      const finding = tr("Findings", "Bevindingen");
      const desc = tr("Description", "Beschrijving");
      if (kind === "findings") {
        const { items, total } = data;
        return {
          total,
          columns: [severity, "CVE", tr("Component", "Component"), tr("Fixed in", "Opgelost in"), status],
          rows: items.map((f) => [
            f.severity,
            f.cve_id || f.title,
            [f.affected_component, f.affected_version].join(" "),
            f.fixed_version ?? "—",
            f.is_acknowledged ? tr("Accepted", "Geaccepteerd") : "Open",
            <>
              {inspect(f.title, f)}
              <Button
                variant="outline"
                size="sm"
                onClick={() =>
                  show(
                    f.is_acknowledged
                      ? { label: tr("Revoke", "Intrekken"), detail: f.title, run: () => api.revoke(f.id), danger: true }
                      : {
                          label: tr("Accept risk", "Risico accepteren"),
                          detail: f.title,
                          content: (
                            <>
                              {reason}
                              {expiry}
                            </>
                          ),
                          run: (get) => api.accept(f.id, get("reason"), new Date(get("expires")).toISOString()),
                        },
                  )
                }
              >
                {f.is_acknowledged ? tr("Revoke", "Intrekken") : tr("Accept risk", "Risico accepteren")}
              </Button>
            </>,
          ]),
        };
      }
      switch (kind) {
        case "scans": {
          const { items, total } = data;
          return {
            total,
            columns: [
              "Artifact",
              tr("Scanner", "Scanner"),
              status,
              finding,
              tr("Critical", "Kritiek"),
              tr("High", "Hoog"),
            ],
            rows: items.map((r) => [
              r.artifact_name || r.artifact_id,
              r.scan_type,
              r.status,
              r.findings_count,
              r.critical_count,
              r.high_count,
              <>
                {inspect(r.artifact_name || r.id, r)}
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => {
                    setScan({ id: r.id, name: r.artifact_name || r.artifact_id, page });
                    setPage(1);
                    setNotice("");
                  }}
                >
                  {finding}
                </Button>
              </>,
            ]),
          };
        }
        case "violations": {
          return {
            total: data.total_violations,
            columns: ["ID", "Watch", severity, desc],
            rows: data.violations.map((v) => [
              v.issue_id,
              v.watch_name,
              v.severity,
              v.description,
              inspect(v.issue_id, v),
            ]),
          };
        }
        case "reports": {
          return {
            total: data.total_reports,
            columns: [name, "Type", status, "Artifacts", tr("Rows", "Rijen")],
            rows: data.reports.map((r) => [
              r.name,
              r.report_type,
              r.status,
              r.num_of_processed_artifacts + " / " + r.total_artifacts,
              r.number_of_rows,
              <>
                {inspect(r.name, r)}
                {r.status === "completed" && (
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() =>
                      show({
                        label: "Export",
                        detail: r.name,
                        content: (
                          <label>
                            {tr("Format", "Formaat")}
                            <select name="format">
                              <option value="csv">CSV</option>
                              <option value="json">JSON</option>
                              <option value="pdf">PDF</option>
                            </select>
                          </label>
                        ),
                        run: async (get) =>
                          download(await api.exportReport(r.id, get("format")), "arsenal-" + r.id + ".zip"),
                      })
                    }
                  >
                    <Download />
                    Export
                  </Button>
                )}
                {["pending", "running"].includes(r.status) ? (
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() =>
                      show({
                        label: tr("Abort", "Afbreken"),
                        detail: r.name,
                        danger: true,
                        run: () => api.abortReport(r.id),
                      })
                    }
                  >
                    {tr("Abort", "Afbreken")}
                  </Button>
                ) : (
                  remove(r.name, () => api.deleteReport(r.id))
                )}
              </>,
            ]),
          };
        }
        case "sbom": {
          return {
            columns: [
              "Artifact",
              tr("Format", "Formaat"),
              tr("Components", "Componenten"),
              tr("Licenses", "Licenties"),
              tr("Generated", "Gegenereerd"),
            ],
            rows: data.map((b) => [
              b.artifact_id,
              b.format,
              b.component_count,
              b.license_count,
              new Date(b.generated_at).toLocaleString(nl ? "nl" : "en"),
              <>
                {inspect(b.format, b)}
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() =>
                    show({
                      label: "Download",
                      detail: b.artifact_id,
                      run: async () => {
                        const { content } = await api.bill(b.id);
                        download(
                          new Blob([JSON.stringify(content, null, 2)], { type: "application/json" }),
                          b.id + ".json",
                        );
                      },
                    })
                  }
                >
                  <Download />
                  Download
                </Button>
              </>,
            ]),
          };
        }
        case "policies": {
          return {
            columns: [name, "Type", desc, tr("Rules", "Regels")],
            rows: data.map((p) => [
              p.name,
              p.type,
              p.description,
              p.rules.length,
              <>
                <Button size="sm" variant="outline" onClick={() => edit(p)}>
                  <Pencil />
                  {tr("Edit", "Bewerken")}
                </Button>
                {remove(p.name, () => api.deletePolicy(p.name, project))}
              </>,
            ]),
          };
        }
        case "watches": {
          return {
            columns: [name, status, tr("Resources", "Bronnen"), tr("Policies", "Beleid")],
            rows: data.map((w) => [
              w.general_data.name,
              w.general_data.active ? tr("Active", "Actief") : tr("Inactive", "Inactief"),
              w.project_resources.resources.length,
              w.assigned_policies.map((p) => p.name).join(", "),
              <>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => edit({ ...w, general_data: { ...w.general_data, active: !!w.general_data.active } })}
                >
                  <Pencil />
                  {tr("Edit", "Bewerken")}
                </Button>
                {remove(w.general_data.name, () => api.deleteWatch(w.general_data.name, project))}
              </>,
            ]),
          };
        }
        case "exceptions": {
          return {
            total: data.total_count,
            columns: [tr("Reason", "Reden"), status, tr("Expires", "Verloopt")],
            rows: data.data.map((e) => [
              e.notes,
              e.is_expired ? tr("Expired", "Verlopen") : tr("Active", "Actief"),
              e.expires_at,
              <>
                {inspect(e.notes, e)}
                {remove(e.notes, () => api.deleteException(e.id))}
              </>,
            ]),
          };
        }
        case "curation": {
          return {
            more: data.length === pageSize,
            columns: [tr("Package", "Pakket"), tr("Version", "Versie"), status, tr("Attestation", "Attestatie")],
            rows: data.map((p) => [
              p.package_name,
              p.version,
              p.status,
              p.attestation_state,
              <>
                {inspect(p.package_name, p)}
                {[true, false].map((approve) => {
                  const label = approve ? tr("Approve", "Goedkeuren") : tr("Block", "Blokkeren");
                  return (
                    <Button
                      key={label}
                      size="sm"
                      variant="outline"
                      onClick={() =>
                        show({
                          label,
                          detail: p.package_name + " · " + p.version,
                          danger: !approve,
                          run: () => (approve ? api.approve(p.id) : api.block(p.id)),
                        })
                      }
                    >
                      {label}
                    </Button>
                  );
                })}
              </>,
            ]),
          };
        }
      }
    },
  });
  const result = grid.data;
  const staging = tab === "curation";
  return (
    <>
      <div className="ar-line">
        <div className="flex items-center gap-3">
          {scan && (
            <Button
              variant="outline"
              onClick={() => {
                setPage(scan.page);
                setScan(undefined);
                setNotice("");
              }}
            >
              ← Scans
            </Button>
          )}
          <h2>{scan?.name ?? tabs[tab][nl ? 1 : 0]}</h2>
          <span className="ar-caption">{scope}</span>
        </div>
        <div className="flex gap-2">
          <Button
            variant="outline"
            aria-label={tr("Refresh", "Vernieuwen")}
            onClick={() => grid.refetch()}
            disabled={grid.isFetching || (staging && !filter)}
          >
            <RefreshCw />
          </Button>
          {!scan && !staging && tab !== "violations" && (
            <Button onClick={action}>
              <Plus />
              {tab === "scans"
                ? tr("Start scan", "Scan starten")
                : tab === "sbom"
                  ? tr("Generate SBOM", "SBOM genereren")
                  : tr("Create", "Aanmaken")}
            </Button>
          )}
        </div>
      </div>
      {(staging || tab === "violations") && (
        <form
          className="flex max-w-lg gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            setPage(1);
            setFilter(String(new FormData(e.currentTarget).get("value") ?? "").trim());
          }}
        >
          <Input
            name="value"
            aria-label={staging ? "Staging repository UUID" : "Watch"}
            placeholder={staging ? "Staging repository UUID" : tr("Watch name", "Naam van watch")}
            required={staging}
            pattern={staging ? uuid : undefined}
          />
          <Button variant="outline">{tr("Apply", "Toepassen")}</Button>
        </form>
      )}
      {notice && <p role="status">{notice}</p>}
      {grid.isError ? (
        <ErrorState error={grid.error} onRetry={() => grid.refetch()} />
      ) : staging && !filter ? (
        <p className="ar-caption">
          {tr(
            "Enter a staging repository UUID to review packages.",
            "Geef een staging-repository-UUID op om pakketten te beoordelen.",
          )}
        </p>
      ) : !result ? (
        <Loading />
      ) : result.rows.length === 0 ? (
        <div className="ar-blank">
          <FileSearch />
          <h2>{tr("No results", "Geen resultaten")}</h2>
        </div>
      ) : (
        <div className="ar-table ar-box">
          <table>
            <thead>
              <tr>
                {result.columns.map((c) => (
                  <th key={c}>{c}</th>
                ))}
                <th className="text-right">{tr("Actions", "Acties")}</th>
              </tr>
            </thead>
            <tbody>
              {result.rows.map((row, i) => (
                <tr key={i}>
                  {row.map((v, j) => (
                    <td
                      key={j}
                      className={
                        j === row.length - 1 ? "text-right space-x-2" : "max-w-sm whitespace-normal break-words"
                      }
                    >
                      {v ?? "—"}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {(page > 1 || result?.more || (result?.total ?? 0) > pageSize) && (
        <div className="ar-line">
          <Button variant="outline" disabled={page === 1} onClick={() => setPage(page - 1)}>
            {tr("Previous", "Vorige")}
          </Button>
          <span>{page}</span>
          <Button
            variant="outline"
            disabled={!result?.more && (result?.total ?? 0) <= page * pageSize}
            onClick={() => setPage(page + 1)}
          >
            {tr("Next", "Volgende")}
          </Button>
        </div>
      )}
      <Dialog
        open={!!dialog}
        onOpenChange={(v) => {
          if (!v && !busy) open(undefined);
        }}
      >
        <DialogContent className="max-h-[90dvh] overflow-y-auto sm:max-w-xl">
          <DialogTitle>{dialog?.label}</DialogTitle>
          <DialogDescription className="break-all">
            {scope}
            {dialog?.detail ? " · " + dialog.detail : ""}
          </DialogDescription>
          <form className="ar-form" onSubmit={submit}>
            {dialog?.content}
            {error && <p role="alert">{error}</p>}
            <div className="flex gap-2 justify-end">
              <Button type="button" disabled={busy} variant="outline" onClick={() => open(undefined)}>
                {tr("Close", "Sluiten")}
              </Button>
              {dialog?.run && (
                <Button type="submit" disabled={busy} variant={dialog.danger ? "destructive" : "default"}>
                  {busy ? "…" : tr("Confirm", "Bevestigen")}
                </Button>
              )}
            </div>
          </form>
        </DialogContent>
      </Dialog>
    </>
  );
}
