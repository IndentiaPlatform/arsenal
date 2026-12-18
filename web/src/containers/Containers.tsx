import { Inbox, Mirror, Unavailable } from "./Operations";
import { useState } from "react";
import { Link, useLocation } from "react-router";
import { useQuery } from "@tanstack/react-query";
import { Button } from "@indentia/ui/primitives/button";
import { Badge } from "@indentia/ui/primitives/badge";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Building2, Boxes, Container, Star, RefreshCw, ScrollText, Hammer } from "lucide-react";
import { containers, type Catalog, type Organization } from "../api/containers";
import { Loading, ErrorState } from "../components/State";
import { Action, base, bytes, Commands, Grid, row, Search, Select, stamp, useNL, Visibility } from "./shared";
import { ActivityView, activityDays, BuildList, Logs } from "./Activity";
import { Images, TagsView, TagHistory } from "./Tags";
import { CreateOrg, CreateRepo, Permissions, SettingsView } from "./Access";
import "./containers.css";

function RepoList({ orgs, user, now }: { orgs: Organization[]; user: string; now: number }) {
  const nl = useNL();
  const [q, set] = useState("");
  const [filter, pick] = useState("");
  const key = "arsenal.starred." + user;
  const [stars, save] = useState<string[]>(() => {
    try {
      const v = JSON.parse(localStorage.getItem(key) ?? "[]");
      return Array.isArray(v) ? v : [];
    } catch {
      return [];
    }
  });
  const entries = orgs
    .flatMap((o) => Object.entries(o.repos).map(([name, r]) => ({ o, name, r, id: o.name + "/" + name })))
    .filter(
      ({ id, r }) =>
        (id + " " + r.description).toLowerCase().includes(q.toLowerCase()) &&
        (filter === "archived"
          ? r.archived
          : !r.archived &&
            (!filter || (filter === "stars" ? stars.includes(id) : filter === (r.internal ? "internal" : "private")))),
    );
  const actions = orgs.flatMap((o) => o.events);
  return (
    <>
      <div className="ar-line">
        <div className="cr-controls">
          <Search label={nl ? "Repositories zoeken" : "Find repositories"} value={q} set={set} />
          <Select
            label="Filter"
            value={filter}
            onChange={pick}
            options={[
              ["", nl ? "Alle actieve" : "All active"],
              ["stars", nl ? "Favorieten" : "Starred"],
              ["private", nl ? "Privé" : "Private"],
              ["internal", nl ? "Intern" : "Internal"],
              ["archived", nl ? "Archief" : "Archived"],
            ]}
          />
        </div>
        <CreateRepo orgs={orgs} />
      </div>
      <Grid
        headers={[
          "★",
          "Repository",
          nl ? "Zichtbaarheid" : "Visibility",
          "Tags",
          nl ? "Opslag" : "Storage",
          nl ? "Activiteit · 14 d" : "Activity · 14 d",
          nl ? "Laatste actie" : "Last action",
        ]}
        rows={entries.map(({ o, name, r, id }) => {
          const active = stars.includes(id);
          const events = actions.filter((e) => e.org === o.name && e.repo === name);
          const counts = activityDays(events, 14).map((b) => b.pull + b.push + b.tag + b.build);
          const max = Math.max(...counts, 1);
          return [
            <Button
              size="icon-sm"
              variant="ghost"
              aria-label={(nl ? "Favoriet " : "Star ") + id}
              aria-pressed={active}
              onClick={() => {
                const next = active ? stars.filter((x) => x !== id) : [...stars, id];
                save(next);
                try {
                  localStorage.setItem(key, JSON.stringify(next));
                } catch {
                  /* optional preference */
                }
              }}
            >
              <Star fill={active ? "currentColor" : "none"} />
            </Button>,
            <div className="cr-id">
              <Link to={base(o.name, name)}>{id}</Link>
              <small>{r.description || "OCI"}</small>
            </div>,
            <Visibility r={r} />,
            Object.values(r.tags).filter((t) => !t.expires || t.expires > now).length,
            bytes(r.bytes),
            <Link className="cr-mini" to={base(o.name, name)} aria-label={id + " · " + counts.join(", ")}>
              {counts.map((n, i) => (
                <i key={i} style={{ height: Math.max(2, (26 * n) / max), opacity: n ? 1 : 0.23 }} />
              ))}
            </Link>,
            r.archived ? (
              <Action
                body={{ ...row(o, name), action: "recover" }}
                subject={id}
                label={nl ? "Herstellen" : "Recover"}
              />
            ) : (
              stamp(events[0]?.time ?? r.created)
            ),
          ];
        })}
      />
    </>
  );
}
function Workspace({ data, now }: { data: Catalog; now: number }) {
  const nl = useNL();
  const { pathname } = useLocation();
  const [, section, id, name, sub, digest] = pathname.split("/");
  const orgs = Object.values(data.organizations);
  const o = Object.hasOwn(data.organizations, id) ? data.organizations[id] : undefined;
  const events = (o ? [...o.events] : orgs.flatMap((o) => o.events)).sort((a, b) => b.time - a.time);
  const limited = (o ? [o] : orgs).some((o) => o.limited);
  const orgTitle = nl ? "Organisaties" : "Organizations";
  const repoTitle = nl ? "Containerrepositories" : "Container repositories";
  const activity = nl ? "Activiteit" : "Activity";
  const logs = nl ? "Gebruikslog" : "Usage logs";
  const acl = nl ? "Toegang" : "Access";
  const settings = nl ? "Instellingen" : "Settings";
  const missing = (
    <div className="ar-blank">
      <h1>{nl ? "Niet gevonden" : "Not found"}</h1>
      <Link to="/containers">{repoTitle}</Link>
    </div>
  );
  function tabs(path: string, selected: string, items: string[][]) {
    return (
      <nav className="ar-tabs" aria-label="OCI">
        {items.map(([suffix, label]) => (
          <Link
            aria-current={suffix === selected ? "page" : undefined}
            key={suffix}
            to={path + (suffix ? "/" + suffix : "")}
          >
            {label}
          </Link>
        ))}
      </nav>
    );
  }
  if (section === "container-builds")
    return (
      <>
        <PageHeading
          icon={<Hammer />}
          title="Builds"
          description={
            nl
              ? "Buildhistorie van alle toegankelijke containerrepositories."
              : "Build history across accessible container repositories."
          }
        />
        <BuildList orgs={orgs} />
        <Unavailable kind="builds" />
      </>
    );
  if (section === "usage-logs")
    return (
      <>
        <PageHeading
          icon={<ScrollText />}
          title={logs}
          description={
            nl
              ? "Filter en exporteer gebeurtenissen van het containerregister."
              : "Filter and export container registry events."
          }
        />
        <Logs events={events} limited={limited} />
      </>
    );
  if (section === "organizations" && !id)
    return (
      <>
        <PageHeading
          icon={<Building2 />}
          title={orgTitle}
          description={
            nl
              ? "Namespaces, teams en opslag van het containerregister."
              : "Namespaces, teams and storage for the container registry."
          }
          actions={data.admin ? <CreateOrg /> : undefined}
        />
        <div className="cr-orgs">
          {orgs.map((o) => (
            <section className="ar-box ar-pad" key={o.name}>
              <div className="ar-line">
                <Link className="cr-org" to={"/organizations/" + o.name}>
                  <Building2 />
                  {o.name}
                </Link>
                <Badge variant="outline">{o.owner ? (nl ? "Beheer" : "Admin") : nl ? "Lid" : "Member"}</Badge>
              </div>
              <p>{o.description || "OCI"}</p>
              <div className="ar-line">
                <span>{Object.keys(o.repos).length} repositories</span>
                {o.owner && <span>{Object.keys(o.teams ?? {}).length} teams</span>}
              </div>
              {o.owner && (
                <>
                  <div className="ar-line">
                    <span>{bytes(o.bytes!)}</span>
                    <span>{o.quota ? bytes(o.quota) : nl ? "Onbeperkt" : "Unlimited"}</span>
                  </div>
                  {!!o.quota && <meter min={0} max={o.quota} value={o.bytes} aria-label="Quota" />}
                </>
              )}
            </section>
          ))}
        </div>
        {!orgs.length && (
          <div className="ar-blank">
            <Building2 />
            <h2>{nl ? "Nog geen organisaties" : "No organizations yet"}</h2>
            <p>
              {data.admin
                ? nl
                  ? "Maak een organisatie om je eerste repository toe te voegen."
                  : "Create an organization to add your first repository."
                : nl
                  ? "Vraag een beheerder om toegang."
                  : "Ask an administrator for access."}
            </p>
          </div>
        )}
      </>
    );
  if (section === "organizations" && o) {
    const selected = name || "";
    const items = [
      ["", "Repositories"],
      ["activity", activity],
      ["logs", logs],
      ...(o.owner
        ? [
            ["teams", nl ? "Teams en leden" : "Teams and members"],
            ["settings", settings],
          ]
        : []),
    ];
    if (!items.some(([k]) => k === selected)) return missing;
    return (
      <>
        <Link to="/organizations">{orgTitle}</Link>
        <PageHeading icon={<Building2 />} title={o.name} description={o.description || "OCI"} />
        {tabs("/organizations/" + o.name, selected, items)}
        {selected === "logs" ? (
          <Logs events={events} limited={limited} />
        ) : selected === "activity" ? (
          <ActivityView events={events} limited={limited} />
        ) : selected === "teams" ? (
          <Permissions o={o} />
        ) : selected === "settings" ? (
          <SettingsView o={o} />
        ) : (
          <RepoList now={now} user={data.user} orgs={[o]} />
        )}
      </>
    );
  }
  if (section === "containers" && !id)
    return (
      <>
        <PageHeading
          icon={<Boxes />}
          title={repoTitle}
          description={
            nl ? "OCI-images, tags en activiteit per repository." : "OCI images, tags and activity by repository."
          }
          actions={
            <Button variant="outline" asChild>
              <Link to="/organizations">
                <Building2 />
                {orgTitle}
              </Link>
            </Button>
          }
        />
        {!orgs.length && data.admin ? (
          <div className="ar-blank">
            <Building2 />
            <h2>{nl ? "Begin met een organisatie" : "Start with an organization"}</h2>
            <CreateOrg />
          </div>
        ) : (
          <RepoList now={now} user={data.user} orgs={orgs} />
        )}
        {!!events.length && <ActivityView events={events} limited={limited} />}
      </>
    );
  if (!o || !Object.hasOwn(o.repos, name)) return missing;
  const repo = o.repos[name];
  const s = { org: o, name, repo, data };
  const selected = sub || "";
  const items = [
    ["", activity],
    ["tags", "Tags"],
    ["images", "Images"],
    ["history", nl ? "Taghistorie" : "Tag history"],
    ["builds", "Builds"],
    ["logs", logs],
    ["inbox", nl ? "Meldingen" : "Notifications"],
    ...(o.owner ? [["mirror", nl ? "Spiegeling" : "Mirroring"]] : []),
    ...(repo.role === "admin"
      ? [
          ["access", acl],
          ["settings", settings],
        ]
      : []),
  ];
  const rows = events.filter((e) => e.repo === name);
  const full = o.name + "/" + name;
  const ref = location.host + "/" + full;
  if (!items.some(([k]) => k === selected)) return missing;
  return (
    <>
      <div className="cr-controls">
        <Link to="/containers">{repoTitle}</Link> / <Link to={"/organizations/" + o.name}>{o.name}</Link>
      </div>
      <PageHeading
        icon={<Container />}
        title={full}
        description={repo.description || "OCI"}
        actions={<Visibility r={repo} />}
      />
      {repo.archived ? (
        <Action body={{ ...row(o, name), action: "recover" }} subject={full} label={nl ? "Herstellen" : "Recover"} />
      ) : (
        <>
          {tabs(base(o.name, name), selected, items)}
          {selected === "tags" ? (
            <TagsView now={now} s={s} />
          ) : selected === "images" ? (
            <Images s={s} digest={digest} />
          ) : selected === "history" ? (
            <TagHistory s={s} />
          ) : selected === "builds" ? (
            <BuildList orgs={[o]} scope={s} />
          ) : selected === "logs" ? (
            <Logs events={rows} limited={limited} />
          ) : selected === "inbox" ? (
            <Inbox s={s} />
          ) : selected === "mirror" ? (
            <Mirror s={s} />
          ) : selected === "access" ? (
            <Permissions o={o} name={name} r={repo} />
          ) : selected === "settings" ? (
            <>
              <SettingsView o={o} name={name} r={repo} />
              <Unavailable kind="operations" />
            </>
          ) : (
            <>
              <div className="ar-line">
                <span>
                  {Object.values(repo.tags).filter((t) => !t.expires || t.expires > now).length} tags ·{" "}
                  {Object.keys(repo.images).length} {Object.keys(repo.images).length === 1 ? "image" : "images"} ·{" "}
                  {bytes(repo.bytes)}
                </span>
                <Link to={base(o.name, name) + "/tags"}>{nl ? "Tags bekijken" : "View tags"} →</Link>
              </div>
              <ActivityView events={rows} limited={limited} />
              <section className="ar-box ar-pad">
                <h2>{nl ? "Client instellen" : "Client setup"}</h2>
                <Commands value={"podman login " + location.host} />
                <Commands
                  value={
                    "podman pull " +
                    ref +
                    ":" +
                    (Object.entries(repo.tags).find(([, t]) => !t.expires || t.expires > now)?.[0] ?? "<tag>")
                  }
                />
                {repo.role !== "read" && !repo.readOnly && <Commands value={"podman push <image> " + ref + ":<tag>"} />}
              </section>
            </>
          )}
        </>
      )}
    </>
  );
}
export function Containers() {
  const nl = useNL();
  const { pathname } = useLocation();
  const result = useQuery({
    queryKey: ["containers", "list"],
    queryFn: containers.list,
    refetchInterval: 30000,
    retry: false,
  });
  if (result.isPending) return <Loading />;
  if (!result.data) return <ErrorState error={result.error} onRetry={() => void result.refetch()} />;
  return (
    <section className="ar-stack cr" key={pathname}>
      <div className="cr-refresh">
        <Button size="sm" variant="ghost" disabled={result.isFetching} onClick={() => void result.refetch()}>
          <RefreshCw />
          {nl ? "Vernieuwen" : "Refresh"}
        </Button>
      </div>
      {result.isError && <ErrorState error={result.error} />}
      <Workspace now={result.dataUpdatedAt} data={result.data} />
    </section>
  );
}
