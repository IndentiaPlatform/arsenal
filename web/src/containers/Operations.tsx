import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { Bell, CircleSlash, Copy, ShieldCheck } from "lucide-react";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { containers } from "../api/containers";
import { Loading, ErrorState } from "../components/State";
import { Action, field, Grid, row, Select, stamp, useNL, type Scope } from "./shared";
import { Logs } from "./Activity";

export function Mirror({ s }: { s: Scope }) {
  const nl = useNL();
  const { repo, org, name } = s;
  const mirror = repo.mirror;
  const sources = Object.entries(org.repos).filter(([k, r]) => k !== name && !r.archived && !r.mirror);
  const scope = { ...row(org, name), action: "mirrorRule" };
  return (
    <FormSectionCard title={nl ? "Repository spiegelen" : "Repository mirroring"} icon={Copy}>
      <div className="ar-stack">
        <p className="ar-caption">
          {nl
            ? "Neem bestaande en nieuwe tags uit een andere repository in deze organisatie over. Een actieve spiegel accepteert geen directe pushes. Beschermde tags en verwijderde brontags blijven behouden."
            : "Copy current and future tags from a repository in this organization. An active mirror blocks direct pushes. Protected tags and tags removed at the source are retained."}
        </p>
        {mirror && (
          <>
            <div className="ar-line">
              <Link to={"/containers/" + org.name + "/" + mirror.source}>
                {org.name}/{mirror.source}
              </Link>
              <code>{mirror.pattern}</code>
              <Badge variant="outline">
                {repo.paused || org.repos[mirror.source]?.archived
                  ? nl
                    ? "Gepauzeerd"
                    : "Paused"
                  : nl
                    ? "Actief"
                    : "Active"}
              </Badge>
            </div>
            <div>
              {stamp(mirror.updated)} · {mirror.changed} {nl ? "gewijzigd" : "changed"} · {mirror.skipped}{" "}
              {nl ? "overgeslagen" : "skipped"}
            </div>
          </>
        )}
        {!sources.length && <p>{nl ? "Maak eerst een tweede repository aan." : "Create another repository first."}</p>}
        {(repo.paused || (!mirror && repo.readOnly)) && (
          <p>
            {nl
              ? "Schakel alleen-lezen uit in Instellingen om synchronisatie toe te staan."
              : "Turn off read-only mode in Settings to allow syncing."}
          </p>
        )}
        <div className="cr-controls">
          {!!sources.length && !repo.paused && (!repo.readOnly || mirror) && (
            <Action
              primary
              label={nl ? "Spiegel instellen" : "Configure mirror"}
              subject={
                nl
                  ? "Deze bron publiceert naar alle lezers van de doelrepository. Overeenkomende tags kunnen worden verplaatst."
                  : "The source publishes to all readers of the destination. Matching tags may be moved."
              }
              submit={nl ? "Synchroniseren" : "Sync now"}
              body={(f) => ({ ...scope, from: field(f, "from"), tag: field(f, "tag") })}
            >
              <label>
                {nl ? "Bronrepository" : "Source repository"}
                <Select
                  label={nl ? "Bron" : "Source"}
                  name="from"
                  initial={mirror?.source}
                  options={sources.map(([k]) => [k, k])}
                />
              </label>
              <label>
                {nl ? "Tagpatroon (* en ?)" : "Tag pattern (* and ?)"}
                <Input required name="tag" defaultValue={mirror?.pattern || "*"} maxLength={128} />
              </label>
            </Action>
          )}
          {mirror && (
            <Action
              danger
              label={nl ? "Spiegel stoppen" : "Stop mirroring"}
              subject={org.name + "/" + name}
              body={scope}
            />
          )}
        </div>
      </div>
    </FormSectionCard>
  );
}
export function Evidence({ s, digest }: { s: Scope; digest: string }) {
  const nl = useNL();
  const evidence = useQuery({
    queryKey: ["containers", "evidence", s.org.name, s.name, digest],
    queryFn: () => containers.evidence(s.org.name, s.name, digest),
  });
  const v = evidence.data;
  return (
    <FormSectionCard title={nl ? "Gepubliceerde inventaris" : "Published inventory"} icon={ShieldCheck}>
      {evidence.isPending ? (
        <Loading />
      ) : evidence.isError ? (
        <ErrorState error={evidence.error} />
      ) : !v ? (
        <p className="ar-caption">
          {nl ? "Geen gepubliceerde inventaris voor deze digest." : "No published inventory for this digest."}
        </p>
      ) : (
        <div className="ar-stack">
          <div className="ar-line">
            <Badge variant={v.snapshot.status === "rejected" ? "destructive" : "secondary"}>{v.snapshot.status}</Badge>
            <span>{v.snapshot.captured}</span>
            <Link to="/admin/supply-chain">{nl ? "Rapporten" : "Reports"}</Link>
          </div>
          <code className="cr-wrap">{v.snapshot.revision}</code>
          {v.findings.length > 0 && (
            <div>
              {nl ? "Bevindingen" : "Findings"} · {v.findings.map((f) => f.issue).join(", ")}
            </div>
          )}
          <Grid
            headers={[
              "Package",
              nl ? "Leverancier" : "Supplier",
              nl ? "Licentie" : "License",
              nl ? "Bevinding" : "Finding",
            ]}
            rows={v.components.map((c) => [c.package, c.supplier, c.license || "—", c.issue || "—"])}
          />
          {!!v.workloads.length && (
            <Grid
              headers={["Workload", nl ? "Omgeving" : "Environment", "Status"]}
              rows={v.workloads.map((w) => [w.workload, w.environment, w.state])}
            />
          )}
          {Math.max(v.findings.length, v.components.length, v.workloads.length) >= 501 && (
            <p>{nl ? "Resultaat begrensd tot 501 regels per tabel." : "Limited to 501 rows per table."}</p>
          )}
        </div>
      )}
    </FormSectionCard>
  );
}

const kinds = ["build", "push", "delete", "mirror", "restore", "tag", "pull", "protect"];
function load(key: string): { kinds: string[]; read: number } {
  try {
    const item = JSON.parse(localStorage.getItem(key) ?? "null");
    if (Array.isArray(item?.kinds) && Number.isFinite(item.read)) return item;
  } catch {
    /* storage disabled */
  }
  return { kinds: [], read: 0 };
}
export function Inbox({ s }: { s: Scope }) {
  const nl = useNL();
  const key = "arsenal.watch." + s.data.user + "/" + s.org.name + "/" + s.name;
  const [prefs, setPrefs] = useState(() => load(key));
  const [failed, setFailed] = useState(false);
  const save = (selected: string[], read: number) => {
    const v = { kinds: selected, read };
    setPrefs(v);
    try {
      localStorage.setItem(key, JSON.stringify(v));
    } catch {
      setFailed(true);
    }
  };
  const events = s.org.events.filter((e) => e.repo === s.name && e.time > prefs.read && prefs.kinds.includes(e.action));
  return (
    <>
      <FormSectionCard icon={Bell} title={nl ? "Meldingen in deze browser" : "Notifications in this browser"}>
        <div className="ar-stack">
          <p className="ar-caption">
            {nl
              ? "Kies gebeurtenissen voor je lokale inbox. De lijst wordt iedere 30 seconden vernieuwd zolang het scherm open is."
              : "Choose events for your local inbox. The list refreshes every 30 seconds while this view is open."}
          </p>
          <div className="cr-controls ar-form cr-filter">
            {kinds.map((k) => (
              <label key={k}>
                <input
                  type="checkbox"
                  checked={prefs.kinds.includes(k)}
                  onChange={(e) =>
                    save(e.target.checked ? [...prefs.kinds, k] : prefs.kinds.filter((x) => x !== k), prefs.read)
                  }
                />
                {k}
              </label>
            ))}
          </div>
          {failed && (
            <p role="alert">{nl ? "Voorkeuren konden niet worden bewaard." : "Preferences could not be saved."}</p>
          )}
        </div>
      </FormSectionCard>
      <div className="ar-line">
        <h2>
          {nl ? "Ongelezen" : "Unread"} · {events.length}
        </h2>
        <Button
          variant="outline"
          disabled={!events.length}
          onClick={() => save(prefs.kinds, Math.max(...events.map((e) => e.time)))}
        >
          {nl ? "Alles als gelezen markeren" : "Mark all read"}
        </Button>
      </div>
      <Logs events={events} compact limited={s.org.limited} />
    </>
  );
}

// Quay features this runtime does not provide. Listed so nobody reads an
// absent control as a passed check or a silently running service.
const unavailable = {
  builds: [
    [
      "Dockerfile builds",
      "Dockerfile-builds",
      "Builds package one reviewed file as a scratch layer; no Dockerfile or command runs.",
      "Builds verpakken één gecontroleerd bestand als scratch-laag; er draait geen Dockerfile of commando.",
    ],
    [
      "Build triggers",
      "Buildtriggers",
      "No VCS provider, webhook or CI trigger starts a build. Start builds here or through the API.",
      "Geen VCS-provider, webhook of CI-trigger start een build. Start builds hier of via de API.",
    ],
  ],
  operations: [
    [
      "Vulnerability scanning",
      "Kwetsbaarheidsscans",
      "No scanner runs. Tags show only inventory evidence that was published for a digest.",
      "Er draait geen scanner. Tags tonen alleen gepubliceerde inventaris voor een digest.",
    ],
    [
      "Image signing",
      "Image-ondertekening",
      "Signatures are stored as ordinary artifacts and never verified.",
      "Handtekeningen worden als gewone artefacten opgeslagen en nooit geverifieerd.",
    ],
    [
      "Geo-replication",
      "Geo-replicatie",
      "Blobs live in one storage location. Mirroring copies between repositories in this registry only.",
      "Blobs staan op één opslaglocatie. Spiegelen kopieert alleen tussen repositories in dit register.",
    ],
    [
      "Garbage collection",
      "Garbage collection",
      "Retention removes tags; unreferenced blobs are not collected and still count towards storage.",
      "Retentie verwijdert tags; blobs zonder verwijzing worden niet opgeruimd en tellen mee voor opslag.",
    ],
    [
      "External notifications",
      "Externe meldingen",
      "Notifications appear in this browser only; no webhook, e-mail or chat delivery.",
      "Meldingen verschijnen alleen in deze browser; geen webhook, e-mail of chat.",
    ],
  ],
} as const;

export function Unavailable({ kind }: { kind: keyof typeof unavailable }) {
  const nl = useNL();
  return (
    <FormSectionCard
      icon={CircleSlash}
      title={nl ? "Niet beschikbaar in deze runtime" : "Not available in this runtime"}
    >
      <dl className="ar-stack">
        {unavailable[kind].map(([en, du, enText, duText]) => (
          <div key={en}>
            <dt>{nl ? du : en}</dt>
            <dd className="ar-caption">{nl ? duText : enText}</dd>
          </div>
        ))}
      </dl>
    </FormSectionCard>
  );
}
