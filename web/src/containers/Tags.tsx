import { Evidence } from "./Operations";
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router";
import { Badge } from "@indentia/ui/primitives/badge";
import { Input } from "@indentia/ui/primitives/input";
import { LockKeyhole, Plus, Tags, History, ArrowLeft, CopyPlus } from "lucide-react";
import { containers } from "../api/containers";
import { ErrorState, Loading } from "../components/State";
import { CopyButton } from "../components/CopyButton";
import {
  Action,
  base,
  bytes,
  Commands,
  field,
  Grid,
  row,
  Search,
  Select,
  short,
  stamp,
  tagPattern,
  useNL,
  type Scope,
} from "./shared";
import { actionName } from "./Activity";

const link = (s: Scope, d: string) => base(s.org.name, s.name) + "/images/" + d;
function digestLink(scope: Scope, d: string | null) {
  return d ? (
    <Link to={link(scope, d)} title={d}>
      <code>{short(d)}</code>
    </Link>
  ) : (
    "—"
  );
}
function TagAction({ s, d, from }: { s: Scope; d?: string; from?: string }) {
  const nl = useNL();
  return (
    <Action
      primary={!d}
      label={
        d ? (
          <>
            <CopyPlus />
            {nl ? "Tag toevoegen" : "Add tag"}
          </>
        ) : (
          <>
            <Plus />
            {nl ? "Nieuwe tag" : "New tag"}
          </>
        )
      }
      subject={
        nl
          ? "Een bestaande tag wordt naar het gekozen image verplaatst. De vorige digest blijft in de geschiedenis."
          : "An existing tag moves to the selected image. The previous digest remains in history."
      }
      body={(f) => ({ ...row(s.org, s.name), action: "tag", tag: field(f, "tag"), digest: d ?? field(f, "digest") })}
    >
      {d ? (
        <code className="cr-wrap">{d}</code>
      ) : (
        <label>
          Image
          <Select
            name="digest"
            label="Image"
            options={Object.entries(s.repo.images).map(([k, v]) => [k, short(k) + " · " + v.platform])}
          />
        </label>
      )}
      <label>
        Tag
        <Input name="tag" required pattern={tagPattern} placeholder={from ? from + "-copy" : "release"} />
      </label>
    </Action>
  );
}
export function TagsView({ s, now }: { s: Scope; now: number }) {
  const nl = useNL();
  const [q, search] = useState("");
  const [status, filter] = useState("");
  const { repo, org, name } = s;
  const edit = !repo.readOnly && repo.role !== "read";
  const tags = Object.entries(repo.tags)
    .filter(([key, t]) => {
      const expired = t.expires !== null && t.expires <= now;
      return (
        (status === "expired" ? expired : status === "protected" ? t.locked : status === "active" ? !expired : true) &&
        [key, t.digest, t.actor, repo.images[t.digest].platform].join(" ").toLowerCase().includes(q.toLowerCase())
      );
    })
    .sort((a, b) => b[1].updated - a[1].updated);
  return (
    <>
      <div className="ar-line">
        <div className="cr-controls">
          <Search label={nl ? "Tag, platform of digest" : "Tag, platform or digest"} value={q} set={search} />
          <Select
            label="Status"
            value={status}
            onChange={filter}
            options={[
              ["", nl ? "Alle tags" : "All tags"],
              ["active", nl ? "Actief" : "Active"],
              ["protected", nl ? "Beschermd" : "Protected"],
              ["expired", nl ? "Verlopen" : "Expired"],
            ]}
          />
        </div>
        {edit && Object.keys(repo.images).length > 0 && <TagAction s={s} />}
      </div>
      <Grid
        headers={[
          "Tag",
          "Digest",
          "Platform",
          nl ? "Grootte" : "Size",
          nl ? "Gewijzigd" : "Updated",
          nl ? "Verloopt" : "Expires",
          nl ? "Acties" : "Actions",
        ]}
        rows={tags.map(([tag, t]) => {
          const image = repo.images[t.digest];
          const action = { ...row(org, name), tag, digest: t.digest };
          const expired = t.expires !== null && t.expires <= now;
          const reference = location.host + "/" + org.name + "/" + name + ":" + tag;
          return [
            <div className="cr-controls">
              {t.locked && <LockKeyhole size={13} />}
              <Link to={link(s, t.digest)}>{tag}</Link>
              {!expired && (
                <CopyButton
                  label={nl ? "Pull-opdracht kopiëren" : "Copy pull command"}
                  text={"podman pull " + reference}
                />
              )}
            </div>,
            digestLink(s, t.digest),
            image.platform || "—",
            bytes(image.bytes),
            <>
              {stamp(t.updated)}
              <small>{t.actor}</small>
            </>,
            expired ? (
              <Badge variant="outline">{nl ? "Verlopen" : "Expired"}</Badge>
            ) : t.expires ? (
              stamp(t.expires)
            ) : (
              "—"
            ),
            <div className="cr-controls">
              {edit ? (
                <>
                  <TagAction s={s} d={t.digest} from={tag} />
                  {repo.role === "admin" && (
                    <Action
                      label={t.locked ? (nl ? "Vrijgeven" : "Unlock") : nl ? "Beschermen" : "Protect"}
                      subject={
                        tag +
                        (t.locked
                          ? ""
                          : nl
                            ? " · Verwijdert de vervaldatum en blokkeert overschrijven en verwijderen."
                            : " · Clears expiry and prevents overwrite or removal.")
                      }
                      body={{ ...action, action: t.locked ? "unprotect" : "protect" }}
                    />
                  )}
                  {!t.locked && (
                    <>
                      <Action
                        label={nl ? "Vervaldatum" : "Expiry"}
                        subject={nl ? "Laat leeg om de vervaldatum te wissen." : "Leave empty to clear expiration."}
                        body={(f) => ({
                          ...action,
                          action: "expire",
                          expires: field(f, "expires") ? new Date(field(f, "expires")).getTime() : null,
                        })}
                      >
                        <label>
                          {nl ? "Lokale tijd" : "Local time"}
                          <Input name="expires" type="datetime-local" />
                        </label>
                      </Action>
                      <Action
                        danger
                        label={nl ? "Verwijderen" : "Delete"}
                        subject={reference}
                        body={{ ...action, action: "delete" }}
                      />
                    </>
                  )}
                </>
              ) : (
                <Link to={link(s, t.digest)}>Details</Link>
              )}
            </div>,
          ];
        })}
        empty={nl ? "Geen tags. Push een image of start een build." : "No tags. Push an image or start a build."}
      />
    </>
  );
}
export function TagHistory({ s }: { s: Scope }) {
  const nl = useNL();
  const [q, search] = useState("");
  return (
    <>
      <Search label={nl ? "Zoek in taghistorie" : "Search tag history"} value={q} set={search} />
      <Grid
        headers={[
          nl ? "Tijd" : "Time",
          "Tag",
          nl ? "Actie" : "Action",
          nl ? "Vorige digest" : "Previous digest",
          nl ? "Nieuwe digest" : "New digest",
          "Account",
          nl ? "Herstellen" : "Restore",
        ]}
        rows={[...s.repo.history]
          .reverse()
          .filter((h) => [h.tag, h.previous, h.digest, h.actor].join(" ").toLowerCase().includes(q.toLowerCase()))
          .map((h) => {
            const d = h.digest || h.previous;
            const current = s.repo.tags[h.tag];
            return [
              stamp(h.time),
              <strong>{h.tag}</strong>,
              actionName(h.action, nl),
              digestLink(s, h.previous),
              digestLink(s, h.digest),
              h.actor,
              d &&
              !s.repo.readOnly &&
              s.repo.role !== "read" &&
              !current?.locked &&
              (current?.digest !== d || current?.expires) ? (
                <Action
                  label={
                    <>
                      <History />
                      {nl ? "Terugzetten" : "Restore"}
                    </>
                  }
                  subject={h.tag + " → " + d}
                  body={{ ...row(s.org, s.name), action: "restore", tag: h.tag, digest: d }}
                />
              ) : (
                "—"
              ),
            ];
          })}
      />
    </>
  );
}
export function Images({ s, digest }: { s: Scope; digest?: string }) {
  const nl = useNL();
  const info = digest ? s.repo.images[digest] : undefined;
  const manifest = useQuery({
    queryKey: ["containers", "manifest", s.org.name, s.name, digest],
    queryFn: () => containers.manifest(s.org.name, s.name, digest!),
    enabled: !!info,
  });
  const tags = (d: string) =>
    Object.entries(s.repo.tags)
      .filter(([, t]) => t.digest === d)
      .map(([k]) => k);
  const [q, set] = useState("");
  if (!digest)
    return (
      <>
        <Search label={nl ? "Zoek in images" : "Find images"} value={q} set={set} />
        <Grid
          headers={[
            "Digest",
            "Tags",
            "Platform",
            nl ? "Lagen" : "Layers",
            nl ? "Grootte" : "Size",
            nl ? "Opgeslagen" : "Stored",
          ]}
          rows={Object.entries(s.repo.images)
            .filter(([d, i]) =>
              [d, i.platform, ...tags(d), ...Object.values(i.labels)].join(" ").toLowerCase().includes(q.toLowerCase()),
            )
            .sort((a, b) => b[1].created - a[1].created)
            .map(([d, i]) => [
              digestLink(s, d),
              tags(d).join(", ") || "—",
              i.platform || i.artifactType || "—",
              Math.max(0, i.layers.length - 1),
              bytes(i.bytes),
              stamp(i.created),
            ])}
        />
      </>
    );
  if (!info) return <p role="alert">{nl ? "Image niet gevonden" : "Image not found"}</p>;
  const ref = location.host + "/" + s.org.name + "/" + s.name + "@" + digest;
  const dest = Object.entries(s.org.repos).filter(
    ([k, r]) => k !== s.name && !r.archived && !r.readOnly && r.role !== "read",
  );
  const attached = Object.entries(s.repo.images).filter(([, i]) => i.subject === digest);
  return (
    <>
      <div className="ar-line">
        <Link to={base(s.org.name, s.name) + "/images"} className="cr-controls">
          <ArrowLeft size={16} />
          Images
        </Link>
        <div className="cr-controls">
          {!s.repo.readOnly && s.repo.role !== "read" && <TagAction s={s} d={digest} />}
          {!!dest.length && (
            <Action
              label={nl ? "Kopiëren naar" : "Copy to"}
              subject={digest}
              body={(f) => ({
                ...row(s.org, field(f, "repo")),
                action: "copy",
                from: s.name,
                digest,
                tag: field(f, "tag"),
              })}
            >
              <label>
                Repository
                <Select name="repo" label="Repository" options={dest.map(([k]) => [k, k])} />
              </label>
              <label>
                Tag
                <Input name="tag" pattern={tagPattern} required />
              </label>
            </Action>
          )}
        </div>
      </div>
      <div className="ar-box ar-pad">
        <div className="ar-line">
          <h2>
            {info.platform || "OCI"} · {bytes(info.bytes)}
          </h2>
          <Badge variant="secondary">{info.mediaType}</Badge>
        </div>
        <Commands value={"podman pull " + ref} />
        <div className="cr-controls">
          <Tags size={15} />
          {tags(digest).map((t) => (
            <Badge key={t} variant="outline">
              {t}
            </Badge>
          ))}
        </div>
        {info.children.map((child) => (
          <Link key={child} className="cr-wrap" to={link(s, child)}>
            {s.repo.images[child]?.platform} · {child}
          </Link>
        ))}
        {info.subject && <div>Subject · {digestLink(s, info.subject)}</div>}
      </div>
      <div className="cr-pair">
        <section className="ar-box ar-pad">
          <h2>Labels</h2>
          {Object.keys(info.labels).length ? (
            Object.entries(info.labels).map(([k, v]) => (
              <code className="cr-wrap" key={k}>
                {k} = {v}
              </code>
            ))
          ) : (
            <p>—</p>
          )}
        </section>
        <section className="ar-box ar-pad">
          <h2>{nl ? "Bijlagen en attestaties" : "Attachments and attestations"}</h2>
          <p>{nl ? "Geen scanstatus of handtekening geverifieerd." : "No scan status or signature verified."}</p>
          {attached.map(([d, i]) => (
            <div key={d}>
              {digestLink(s, d)} · {i.artifactType || i.mediaType}
            </div>
          ))}
        </section>
      </div>
      {s.data.admin && <Evidence s={s} digest={digest} />}
      <div className="ar-box ar-pad">
        <h2>Manifest</h2>
        {manifest.isPending ? (
          <Loading />
        ) : manifest.isError ? (
          <ErrorState error={manifest.error} />
        ) : (
          <pre>{JSON.stringify(manifest.data, null, 2)}</pre>
        )}
      </div>
    </>
  );
}
