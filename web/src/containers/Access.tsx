import { useNavigate } from "react-router";
import { Input } from "@indentia/ui/primitives/input";
import { Button } from "@indentia/ui/primitives/button";
import { Badge } from "@indentia/ui/primitives/badge";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { Building2, Plus, Users, Settings } from "lucide-react";
import { type Organization, type Repository } from "../api/containers";
import { Action, base, bytes, Failure, field, Grid, namePattern, row, Select, useAction, useNL } from "./shared";
export function CreateOrg() {
  const nl = useNL();
  const nav = useNavigate();
  return (
    <Action
      primary
      label={
        <>
          <Plus />
          {nl ? "Nieuwe organisatie" : "New organization"}
        </>
      }
      subject={nl ? "Gebruik een unieke naam voor de OCI-namespace." : "Choose a unique OCI namespace."}
      body={(f) => ({ action: "createOrg", org: field(f, "org"), description: field(f, "description") })}
      after={(c) => nav("/organizations/" + c.org)}
    >
      <label>
        {nl ? "Organisatienaam" : "Organization name"}
        <Input name="org" autoComplete="off" required pattern={namePattern} placeholder="studio" />
      </label>
      <label>
        {nl ? "Beschrijving" : "Description"}
        <Input name="description" maxLength={2000} />
      </label>
    </Action>
  );
}
export function CreateRepo({ orgs }: { orgs: Organization[] }) {
  const nl = useNL();
  const nav = useNavigate();
  const list = orgs.filter((o) => o.owner);
  if (!list.length) return null;
  return (
    <Action
      primary
      label={
        <>
          <Plus />
          {nl ? "Nieuwe repository" : "New repository"}
        </>
      }
      subject={nl ? "Nieuwe repositories zijn standaard privé." : "Repositories start private."}
      body={(f) => ({
        ...row(
          list.find((o) => o.name === field(f, "org"))!,
          field(f, "repo"),
        ),
        action: "createRepo",
        description: field(f, "description"),
        internal: f.has("internal"),
      })}
      after={(c) => nav(base(c.org, c.repo!))}
    >
      <label>
        {nl ? "Organisatie" : "Organization"}
        <Select label={nl ? "Organisatie" : "Organization"} name="org" options={list.map((o) => [o.name, o.name])} />
      </label>
      <label>
        {nl ? "Repositorynaam" : "Repository name"}
        <Input name="repo" required pattern={namePattern} placeholder="api" />
      </label>
      <label>
        {nl ? "Beschrijving" : "Description"}
        <Input name="description" maxLength={2000} />
      </label>
      <label>
        <input type="checkbox" name="internal" />
        {nl ? "Intern leesbaar voor alle ingelogde accounts" : "Internal read access for all signed-in accounts"}
      </label>
    </Action>
  );
}
export function Permissions({ o, name = "", r }: { o: Organization; name?: string; r?: Repository }) {
  const nl = useNL();
  const roles: [string, string][] = [
    ["read", nl ? "Lezen" : "Read"],
    ["write", nl ? "Schrijven" : "Write"],
    ["admin", nl ? "Beheer" : "Admin"],
  ];
  const scope = row(o, name);
  const users = (r ? r.users : o.members) ?? {};
  const grant = (isTeam: boolean, key?: string, current?: string) => {
    const k = isTeam ? "team" : "account";
    const title = isTeam ? "Team" : "Account";
    return (
      <Action
        label={
          key
            ? nl
              ? "Wijzigen"
              : "Edit"
            : isTeam
              ? nl
                ? "Team koppelen"
                : "Grant team access"
              : nl
                ? "Account toevoegen"
                : "Grant account access"
        }
        subject={
          key ||
          (isTeam
            ? nl
              ? "Team binnen deze organisatie"
              : "Team in this organization"
            : nl
              ? "Gebruik een bestaand gebruikers- of serviceaccount."
              : "Use an existing user or service account.")
        }
        body={(f) => ({
          ...scope,
          action: r ? (isTeam ? "teamGrant" : "userGrant") : "member",
          [k]: key || field(f, k),
          role: field(f, "role"),
        })}
      >
        {!key && (
          <label>
            {title}
            {isTeam && o.teams ? (
              <Select label={title} name={k} options={Object.keys(o.teams).map((v) => [v, v])} />
            ) : (
              <Input name={k} required maxLength={255} />
            )}
          </label>
        )}
        <label>
          {nl ? "Rol" : "Role"}
          <Select name="role" label={nl ? "Rol" : "Role"} options={roles} initial={current} />
        </label>
      </Action>
    );
  };
  const ungrant = (team: boolean, key: string) => (
    <Action
      danger
      label={nl ? "Intrekken" : "Revoke"}
      subject={key}
      body={{
        ...scope,
        action: r ? (team ? "teamGrant" : "userGrant") : "member",
        [team ? "team" : "account"]: key,
        role: "none",
      }}
    />
  );
  return (
    <>
      <div className="ar-line">
        <h2>{nl ? "Directe toegang" : "Direct grants"}</h2>
        <div className="cr-controls">
          {grant(false)}
          {r && (!o.teams || !!Object.keys(o.teams).length) && grant(true)}
        </div>
      </div>
      <p className="ar-caption">
        {nl
          ? "De hoogste rol van account, teams en organisatie geldt. Organisatierollen gelden voor alle repositories."
          : "The highest role across account, team and organization grants applies. Organization roles cover all repositories."}
      </p>
      <Grid
        headers={[nl ? "Naam" : "Name", "Type", nl ? "Rol" : "Role", nl ? "Acties" : "Actions"]}
        rows={[
          ...Object.entries(users).map(([k, v]) => [
            k,
            "Account",
            v,
            <div className="cr-controls">
              {grant(false, k, v)}
              {ungrant(false, k)}
            </div>,
          ]),
          ...Object.entries(r?.teams ?? {}).map(([k, v]) => [
            k,
            "Team",
            v,
            <div className="cr-controls">
              {grant(true, k, v)}
              {ungrant(true, k)}
            </div>,
          ]),
        ]}
      />
      {!r && (
        <>
          <div className="ar-line">
            <h2>Teams</h2>
            <Action
              label={
                <>
                  <Plus />
                  {nl ? "Nieuw team" : "New team"}
                </>
              }
              subject={o.name}
              body={(f) => ({ ...scope, action: "team", team: field(f, "team") })}
            >
              <label>
                {nl ? "Teamnaam" : "Team name"}
                <Input name="team" pattern={namePattern} required />
              </label>
            </Action>
          </div>
          {Object.entries(o.teams ?? {}).map(([team, people]) => (
            <FormSectionCard title={team} icon={Users} key={team}>
              <div className="ar-stack">
                <div className="ar-line">
                  <Badge variant="outline">
                    {people.length} {nl ? "leden" : "members"}
                  </Badge>
                  <div className="cr-controls">
                    <Action
                      label={nl ? "Lid toevoegen" : "Add member"}
                      subject={team}
                      body={(f) => ({ ...scope, action: "teamAdd", team, account: field(f, "account") })}
                    >
                      <label>
                        Account
                        <Input name="account" required maxLength={255} />
                      </label>
                    </Action>
                    <Action
                      danger
                      label={nl ? "Team verwijderen" : "Delete team"}
                      subject={team + (nl ? " · Verwijdert alle teamrechten." : " · Removes all grants for this team.")}
                      body={{ ...scope, action: "teamRemove", team }}
                    />
                  </div>
                </div>
                {people.map((p) => (
                  <div className="ar-line" key={p}>
                    {p}
                    <Action
                      danger
                      label={nl ? "Lid verwijderen" : "Remove member"}
                      subject={p}
                      body={{ ...scope, action: "teamDrop", account: p, team }}
                    />
                  </div>
                ))}
              </div>
            </FormSectionCard>
          ))}
        </>
      )}
    </>
  );
}
export function SettingsView({ o, name = "", r }: { o: Organization; name?: string; r?: Repository }) {
  const nl = useNL();
  const op = useAction();
  const nav = useNavigate();
  return (
    <>
      <FormSectionCard icon={r ? Settings : Building2} title={r ? o.name + "/" + name : o.name}>
        <form
          className="ar-form"
          onChange={() => op.reset()}
          onSubmit={(e) => {
            e.preventDefault();
            const f = new FormData(e.currentTarget);
            op.mutate({
              ...row(o, name),
              description: field(f, "description"),
              ...(r
                ? {
                    action: "repoSettings",
                    internal: f.has("internal"),
                    readOnly: f.has("readOnly"),
                    keep: Number(field(f, "keep")),
                  }
                : { action: "orgSettings", quota: Number(field(f, "quota")) * 1048576 }),
            });
          }}
        >
          <label>
            {nl ? "Beschrijving" : "Description"}
            <Input name="description" maxLength={2000} defaultValue={r ? r.description : o.description} />
          </label>
          {r ? (
            <>
              <label>
                <input type="checkbox" name="internal" defaultChecked={r.internal} />
                {nl
                  ? "Intern leesbaar voor alle ingelogde accounts"
                  : "Internal read access for all signed-in accounts"}
              </label>
              <label>
                <input type="checkbox" name="readOnly" defaultChecked={r.paused ?? r.readOnly} />
                {nl ? "Alleen-lezen. Blokkeer pushes en tagwijzigingen." : "Read only. Block pushes and tag edits."}
              </label>
              <label>
                {nl ? "Aantal recente tags bewaren" : "Recent tags to keep"}
                <Input type="number" min={0} max={10000} required name="keep" defaultValue={r.keep} />
              </label>
              <p>
                {nl
                  ? "Bij de volgende tagwijziging worden oudere onbeschermde tags verwijderd. 0 schakelt opruimen uit. Images blijven beschikbaar via digest."
                  : "On the next tag assignment, remove older unprotected tags. Set 0 to disable pruning. Images remain available by digest."}
              </p>
            </>
          ) : (
            <>
              <label>
                {nl ? "Opslagquotum in MiB" : "Storage quota in MiB"}
                <Input
                  type="number"
                  min={0}
                  step={1}
                  required
                  name="quota"
                  defaultValue={Math.ceil((o.quota ?? 0) / 1048576)}
                />
              </label>
              <p>
                {bytes(o.bytes ?? 0)} ·{" "}
                {nl
                  ? "Inclusief archief en historie. 0 voor onbeperkt."
                  : "Includes retained and archived content. Set 0 for unlimited."}
              </p>
            </>
          )}
          <div className="cr-controls">
            <Button type="submit" disabled={op.isPending}>
              {nl ? "Opslaan" : "Save"}
            </Button>
            {op.isSuccess && <span role="status">{nl ? "Opgeslagen" : "Saved"}</span>}
            <Failure error={op.error} />
          </div>
        </form>
      </FormSectionCard>
      {r && (
        <div className="ar-box ar-pad ar-line">
          <p>
            {nl
              ? "Archiveren blokkeert pulls en pushes. Een beheerder kan dit herstellen."
              : "Archiving blocks pulls and pushes. An administrator can restore the repository."}
          </p>
          <Action
            danger
            label={nl ? "Archiveren" : "Archive repository"}
            subject={o.name + "/" + name}
            body={{ ...row(o, name), action: "archive" }}
            after={() => nav("/organizations/" + o.name)}
          />
        </div>
      )}
    </>
  );
}
