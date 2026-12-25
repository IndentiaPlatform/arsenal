import { useState } from "react";
import { Link } from "react-router";
import { ChartPanel } from "@indentia/ui/ops/charts/chart-panel";
import { KpiStrip } from "@indentia/ui/ops/kpi";
import { Button } from "@indentia/ui/primitives/button";
import { Badge } from "@indentia/ui/primitives/badge";
import { Input } from "@indentia/ui/primitives/input";
import { ArrowDownToLine, ArrowUpFromLine, Tags, Hammer, Download, ChevronRight } from "lucide-react";
import { type Activity, type Build, type Organization } from "../api/containers";
import { Action, base, field, Grid, row, Search, Select, short, stamp, tagPattern, useNL, type Scope } from "./shared";
const day = 86400000;
const keys = ["pull", "push", "tag", "build"] as const;
function category(action: string) {
  if (action === "pull" || action === "push" || action === "build") return action;
  if (["tag", "copy", "delete", "restore", "protect", "unprotect", "expire"].includes(action)) return "tag";
}
export function activityDays(events: Activity[], days: number, until = Date.now()) {
  const end = new Date(until).setUTCHours(0, 0, 0, 0);
  const start = end - day * (days - 1);
  const bins = Array.from({ length: days }, (_, i) => ({
    date: new Date(start + i * day).toISOString().slice(0, 10),
    pull: 0,
    push: 0,
    tag: 0,
    build: 0,
  }));
  for (const event of events) {
    const key = category(event.action);
    const bin = bins[Math.floor((event.time - start) / day)];
    if (key && bin) bin[key]++;
    if (bin && event.action === "mirror") bin.tag += Number(event.detail) || 0;
  }
  return bins;
}
const labels: Record<string, [string, string]> = {
  mirrorRule: ["Mirror configured", "Spiegel ingesteld"],
  mirror: ["Tags mirrored", "Tags gespiegeld"],
  createOrg: ["Organization created", "Organisatie aangemaakt"],
  createRepo: ["Repository created", "Repository aangemaakt"],
  repoSettings: ["Repository settings", "Repository-instellingen"],
  orgSettings: ["Organization settings", "Organisatie-instellingen"],
  archive: ["Archived", "Gearchiveerd"],
  recover: ["Recovered", "Hersteld"],
  tag: ["Tagged", "Tag ingesteld"],
  restore: ["Restored", "Teruggezet"],
  expire: ["Expiration", "Vervaldatum"],
  delete: ["Tag removed", "Tag verwijderd"],
  protect: ["Protected", "Beschermd"],
  unprotect: ["Unprotected", "Bescherming verwijderd"],
  copy: ["Copied", "Gekopieerd"],
  upload: ["Layer upload", "Laag geüpload"],
  team: ["Team created", "Team aangemaakt"],
  teamRemove: ["Team removed", "Team verwijderd"],
  teamAdd: ["Team member added", "Teamlid toegevoegd"],
  teamDrop: ["Team member removed", "Teamlid verwijderd"],
  member: ["Membership", "Lidmaatschap"],
  teamGrant: ["Team access", "Teamtoegang"],
  userGrant: ["Account access", "Accounttoegang"],
  push: ["Push", "Push"],
  pull: ["Pull", "Pull"],
  build: ["Build", "Build"],
  prune: ["Pruned", "Opgeschoond"],
};
export function actionName(key: string, nl: boolean) {
  return labels[key]?.[nl ? 1 : 0] ?? key;
}
export function ActivityView({ events, limited }: { events: Activity[]; limited: boolean }) {
  const nl = useNL();
  const [days, range] = useState(14);
  const [selected, select] = useState("");
  const bins = activityDays(events, days);
  const max = Math.max(1, ...bins.map((b) => keys.reduce((s, k) => s + b[k], 0)));
  const legend = ["Pulls", "Pushes", nl ? "Tagwijzigingen" : "Tag changes", "Builds"];
  const icons = [ArrowDownToLine, ArrowUpFromLine, Tags, Hammer];
  const active = bins.find((b) => b.date === selected);
  const count = (i: number) => (active ? active[keys[i]] : bins.reduce((s, b) => s + b[keys[i]], 0));
  const sample = events.filter(
    (e) =>
      new Date(e.time).toISOString().slice(0, 10) >= (selected || bins[0].date) &&
      (!selected || new Date(e.time).toISOString().startsWith(selected)),
  );
  return (
    <>
      <KpiStrip
        dense
        className="ar-registry-summary"
        metrics={keys.map((k, i) => {
          const Icon = icons[i];
          return { id: k, label: legend[i], value: count(i), icon: <Icon /> };
        })}
      />
      <ChartPanel
        title={nl ? "Repositoryactiviteit" : "Repository activity"}
        subtitle={(selected || bins[0].date + " – " + bins.at(-1)!.date) + " UTC"}
        toolbar={
          <Select
            label={nl ? "Periode" : "Period"}
            options={[7, 14, 30, 90].map((n) => [String(n), n + (nl ? " dagen" : " days")])}
            value={String(days)}
            onChange={(v) => {
              range(+v);
              select("");
            }}
          />
        }
      >
        <div className="cr-legend">
          {keys.map((k, i) => (
            <span key={k}>
              <i data-kind={k} />
              {legend[i]}
            </span>
          ))}
          {active && (
            <Button size="sm" variant="ghost" onClick={() => select("")}>
              {nl ? "Alle dagen" : "All days"}
            </Button>
          )}
        </div>
        <div className="cr-chart" style={{ gridTemplateColumns: "repeat(" + days + ", minmax(0,1fr))" }}>
          {bins.map((b) => {
            const text = b.date + " · " + keys.map((k, i) => legend[i] + " " + b[k]).join(" · ");
            return (
              <button
                key={b.date}
                aria-label={text}
                title={text}
                aria-pressed={selected === b.date}
                onClick={() => select(b.date === selected ? "" : b.date)}
              >
                {keys.map((k) => (
                  <span key={k} data-kind={k} style={{ height: (b[k] * 100) / max + "%" }} />
                ))}
              </button>
            );
          })}
        </div>
        <div className="cr-axis">
          {[0, Math.floor(days / 2), days - 1].map((i) => (
            <span key={i}>{bins[i].date.slice(5)}</span>
          ))}
        </div>
      </ChartPanel>
      <h2>{nl ? "Recente activiteit" : "Recent activity"}</h2>
      <Logs events={sample.slice(0, 8)} limited={limited} compact />
    </>
  );
}
function download(items: Activity[]) {
  const link = document.createElement("a");
  const file = URL.createObjectURL(new Blob([JSON.stringify(items, null, 2)], { type: "application/json" }));
  link.href = file;
  link.download = "arsenal-usage.json";
  link.click();
  setTimeout(() => URL.revokeObjectURL(file), 1000);
}
export function Logs({
  events,
  limited,
  compact = false,
}: {
  events: Activity[];
  limited: boolean;
  compact?: boolean;
}) {
  const nl = useNL();
  const [text, search] = useState("");
  const [kind, set] = useState("");
  const [since, start] = useState("");
  const [until, end] = useState("");
  const [limit, more] = useState(50);
  const filtered = events.filter(
    (e) =>
      (!kind || kind === e.action) &&
      (!since || e.time >= Date.parse(since)) &&
      (!until || e.time < Date.parse(until) + day) &&
      [e.actor, e.org + "/" + e.repo, e.detail].join(" ").toLowerCase().includes(text.toLowerCase()),
  );
  return (
    <>
      {limited && (
        <p className="ar-caption">
          {nl
            ? "Gebaseerd op de laatste 2.000 gebeurtenissen per organisatie."
            : "Based on the latest 2,000 events per organization."}
        </p>
      )}
      {!compact && (
        <div className="cr-controls ar-form cr-filter">
          <Search label={nl ? "Account, pad of digest" : "Account, path or digest"} value={text} set={search} />
          <Select
            label={nl ? "Actie" : "Action"}
            value={kind}
            onChange={set}
            options={[
              ["", nl ? "Alle acties" : "All actions"],
              ...Array.from(new Set(events.map((e) => e.action)))
                .sort()
                .map((a): [string, string] => [a, actionName(a, nl)]),
            ]}
          />
          <label>
            {nl ? "Vanaf UTC" : "From UTC"}
            <Input type="date" value={since} onChange={(e) => start(e.target.value)} />
          </label>
          <label>
            {nl ? "Tot en met UTC" : "Through UTC"}
            <Input type="date" value={until} onChange={(e) => end(e.target.value)} />
          </label>
          <Button variant="outline" disabled={!filtered.length} onClick={() => download(filtered)}>
            <Download />
            JSON · {filtered.length}
          </Button>
        </div>
      )}
      <Grid
        headers={[nl ? "Tijd" : "Time", nl ? "Actie" : "Action", "Repository", "Account", "Details"]}
        rows={filtered.slice(0, limit).map((e) => [
          stamp(e.time),
          <Badge variant="secondary">{actionName(e.action, nl)}</Badge>,
          e.repo ? (
            <Link to={base(e.org, e.repo)}>
              {e.org}/{e.repo}
            </Link>
          ) : (
            <Link to={"/organizations/" + e.org}>{e.org}</Link>
          ),
          e.actor,
          <code className="cr-wrap">{e.detail || "—"}</code>,
        ])}
      />
      {filtered.length > limit && (
        <Button variant="outline" onClick={() => more(limit + 50)}>
          {nl ? "Meer tonen" : "Show more"}
        </Button>
      )}
    </>
  );
}
export function BuildList({ orgs, scope }: { orgs: Organization[]; scope?: Scope }) {
  const nl = useNL();
  const [text, search] = useState("");
  const builds = orgs
    .flatMap((o) =>
      Object.entries(o.repos).flatMap(([name, r]) =>
        scope && name !== scope.name ? [] : r.builds.map((b) => ({ b, name, o })),
      ),
    )
    .sort((a, b) => b.b.started - a.b.started)
    .filter(({ name, o, b }) =>
      [o.name + "/" + name, b.tag, b.actor, b.path, b.status, b.digest, b.id]
        .join(" ")
        .toLowerCase()
        .includes(text.toLowerCase()),
    );
  const can = scope?.data.admin && !scope.repo.readOnly;
  const build = (b?: Build) => (
    <Action
      primary={!b}
      label={
        b ? (
          nl ? (
            "Opnieuw bouwen"
          ) : (
            "Rebuild"
          )
        ) : (
          <>
            <Hammer />
            {nl ? "Nieuwe build" : "New build"}
          </>
        )
      }
      subject={
        nl
          ? "Bouw een OCI-image vanaf scratch met één vrijgegeven bestand, maximaal 32 MiB."
          : "Build a scratch OCI image from one released file up to 32 MiB."
      }
      submit={nl ? "Build starten" : "Start build"}
      body={(f) => ({
        ...row(scope!.org, scope!.name),
        action: "build",
        source: field(f, "source"),
        path: field(f, "path"),
        arch: field(f, "arch"),
        executable: f.has("executable"),
        tag: field(f, "tag"),
      })}
    >
      <label>
        {nl ? "Bronrepository" : "Source repository"}
        <Input required name="source" placeholder="inventory" defaultValue={b?.source} />
      </label>
      <label>
        {nl ? "Bestandspad" : "File path"}
        <Input required name="path" placeholder="example.json" defaultValue={b?.path} />
      </label>
      <div className="cr-pair">
        <label>
          Tag
          <Input required pattern={tagPattern} name="tag" defaultValue={b?.tag} />
        </label>
        <label>
          Platform
          <Select
            label="Platform"
            name="arch"
            options={[
              ["amd64", "linux/amd64"],
              ["arm64", "linux/arm64"],
            ]}
            initial={b?.arch}
          />
        </label>
      </div>
      <label>
        <input name="executable" type="checkbox" defaultChecked={b?.executable} />
        {nl ? "Gebruik als uitvoerbaar startbestand" : "Use as executable entrypoint"}
      </label>
    </Action>
  );
  return (
    <>
      <div className="ar-line">
        <Search label={nl ? "Builds zoeken" : "Find builds"} value={text} set={search} />
        {can && build()}
      </div>
      <div className="ar-box cr-builds">
        {!builds.length && <p className="ar-pad">{nl ? "Geen builds gevonden." : "No builds found."}</p>}
        {builds.map(({ o, name, b }) => (
          <details key={b.id}>
            <summary>
              <ChevronRight />
              <Badge variant={b.status === "completed" ? "secondary" : "destructive"}>
                {b.status === "completed" ? (nl ? "Voltooid" : "Completed") : nl ? "Mislukt" : "Failed"}
              </Badge>
              <strong>
                {o.name}/{name}:{b.tag}
              </strong>
              <code>{b.digest ? short(b.digest) : "—"}</code>
              <span>
                {stamp(b.started)} · {b.actor}
              </span>
            </summary>
            <div className="ar-pad">
              <div className="ar-line">
                <Link to={base(o.name, name) + "/builds"}>
                  {o.name}/{name}
                </Link>
                <span>
                  linux/{b.arch} · {b.finished - b.started} ms · {b.id}
                </span>
                {can && build(b)}
              </div>
              <pre>{b.log.join("\n")}</pre>
            </div>
          </details>
        ))}
      </div>
    </>
  );
}
