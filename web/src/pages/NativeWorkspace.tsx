import { KpiStrip } from "@indentia/ui/ops/kpi";
import { Database, HardDrive, PackageCheck, TriangleAlert } from "lucide-react";
import { MetadataPanel } from "@indentia/ui/ops/data";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Badge } from "@indentia/ui/primitives/badge";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { FileBox, Fingerprint, Files, LockKeyhole, ShieldCheck, UserRound, Workflow } from "lucide-react";
import { Jobs, SupplyChain } from "./NativeTasks";
import { ModelsPage } from "../models/ModelsPage";
import { allows, registry, myGrants } from "../api/native";
import { ConfirmAction } from "../components/ConfirmAction";
import type { ArtifactSearchInfo } from "../api/types";
import { lazy, useState } from "react";
import { useQuery, useMutation } from "@tanstack/react-query";
import { Link, useLocation } from "react-router";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { Search, Download, Upload } from "lucide-react";
import { artifactory, artifactoryPaths, auth, buildUrl } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";

const Containers = lazy(() => import("../containers/Containers").then((m) => ({ default: m.Containers })));
function NativeIdentity() {
  const nl = useI18n().locale === "nl";
  const providers = useQuery({ queryKey: ["sso-providers"], queryFn: ({ signal }) => auth.ssoProviders(signal) });
  return (
    <section className="ar-stack">
      <PageHeading icon={<LockKeyhole />} title={nl ? "Identiteitsproviders" : "Identity providers"} />
      <div className="ar-box ar-pad">
        <h2>OpenID Connect</h2>
        {providers.isPending ? (
          <Loading />
        ) : providers.isError ? (
          <ErrorState error={providers.error} onRetry={() => providers.refetch()} />
        ) : providers.data.length ? (
          providers.data.map((p) => (
            <p key={p.id} className="ar-good">
              {p.name} · {nl ? "Geconfigureerd" : "Configured"}
            </p>
          ))
        ) : (
          <p>{nl ? "Geen provider geconfigureerd" : "No provider configured"}</p>
        )}
        <p>
          {nl
            ? "De beheerder stelt de issuer, client en accountkoppelingen in op de server. Deze runtime gebruikt bestaande accounts."
            : "This runtime uses existing accounts. The server operator configures the issuer, client and account bindings."}
        </p>
        <p>Redirect URI</p>
        <code className="break-all">{new URL(buildUrl("/api/v1/auth/sso/oidc/callback"), location.origin).href}</code>
      </div>
    </section>
  );
}
const validPath = (path: string) =>
  !!path && !path.includes("\\") && path.split("/").every((p) => !!p && p !== "." && p !== "..");

function Registry({ initial }: { initial: { name: string; repo: string; mode: string } }) {
  const nl = useI18n().locale === "nl";
  const me = useQuery(myGrants);
  const [query, search] = useState(initial);
  const [mode, setMode] = useState(initial.mode);
  const hits = useQuery({
    queryKey: ["native-artifacts", query],
    retry: false,
    queryFn: async ({ signal }): Promise<ArtifactSearchInfo[]> => {
      if (query.mode === "glob") return artifactory.searchArtifactInfo(query.name, query.repo || undefined, signal);
      const data = await registry.search(query.name, query.repo || undefined);
      if (data.items)
        return data.items.map((item) => ({
          repo: item.repository,
          path: item.path,
          uri: item.repository + "/" + item.path,
          sha256: item.sha256,
          quarantine: item.quarantine,
          size: String(item.size),
          downloadable: true,
        }));
      return (data.results ?? []).map((hit) => ({
        repo: hit.repository_key,
        path: hit.path,
        uri: hit.repository_key + "/" + hit.path,
        quarantine: hit.quarantine_status,
        size: String(hit.size_bytes),
        downloadable: hit.quarantine_status !== "rejected",
      }));
    },
  });
  const remove = useMutation({ mutationFn: registry.remove, onSuccess: () => hits.refetch(), retry: false });
  const records = hits.data;
  const canWrite = me.data?.admin || me.data?.grants.some((g) => g.actions.includes("write"));
  const [progress, setProgress] = useState(0);
  const deploy = useMutation({
    mutationFn: async (form: FormData) => {
      setProgress(0);
      const repo = String(form.get("repository"));
      const file = form.get("file");
      const path = String(form.get("path")).trim() || (file instanceof File ? file.name : "");
      if (!(file instanceof File) || !validPath(path) || path.length > 2048)
        throw Error(nl ? "Ongeldig pad" : "Invalid path");
      if (file.size > 1024 ** 3) throw Error(nl ? "Maximaal 1 GiB" : "Maximum file size is 1 GiB");
      const digest = await crypto.subtle.digest("SHA-256", await file.arrayBuffer());
      const sha256 = [...new Uint8Array(digest)].map((n) => n.toString(16).padStart(2, "0")).join("");
      await artifactory.deploy(repo, path, file, { checksums: { sha256 }, onProgress: setProgress });
      return { path: repo + "/" + path, sha256 };
    },
    retry: false,
  });
  return (
    <section className="ar-stack">
      <PageHeading
        icon={<Files />}
        title={nl ? "Artefacten" : "Artifacts"}
        description={
          nl
            ? "Zoek op bestandsnaam, pad of SHA-256 en controleer de status vóór gebruik."
            : "Find files by name, path or SHA-256 and check their status before use."
        }
        actions={
          <Button variant="outline" asChild>
            <Link to="/profile">
              <UserRound />
              {nl ? "Mijn toegang" : "My access"}
            </Link>
          </Button>
        }
      />
      {me.isError && <ErrorState error={me.error} />}
      {records && (
        <KpiStrip
          dense
          className="ar-registry-summary"
          metrics={[
            { id: "files", label: nl ? "Gevonden" : "Matching files", value: records.length, icon: <Files /> },
            {
              id: "repositories",
              label: "Repositories",
              value: new Set(records.map((r) => r.repo)).size,
              icon: <Database />,
            },
            {
              id: "bytes",
              label: nl ? "Bestandsgrootte" : "Combined size",
              value: records.every((r) => Number.isFinite(Number(r.size)))
                ? Intl.NumberFormat(nl ? "nl" : "en", { notation: "compact", maximumFractionDigits: 2 }).format(
                    records.reduce((n, r) => n + Number(r.size), 0),
                  ) + " B"
                : "—",
              icon: <HardDrive />,
            },
            {
              id: "blocked",
              label: nl ? "Afgekeurd" : "Rejected",
              value: records.filter((r) => r.quarantine === "rejected").length,
              icon: <TriangleAlert />,
            },
          ]}
        />
      )}
      {query.mode === "quick" && !query.repo && records?.length === 50 && (
        <p className="ar-caption">
          {nl ? "Eerste 50 resultaten. Verfijn de zoekterm." : "First 50 results. Refine your search."}
        </p>
      )}
      <FormSectionCard title={nl ? "Bestand zoeken" : "Find a file"} icon={Search}>
        <form
          className="ar-form"
          onSubmit={(e) => {
            e.preventDefault();
            const f = new FormData(e.currentTarget);
            const next = { mode, name: String(f.get("name")).trim(), repo: String(f.get("repo")).trim() };
            if (next.name === query.name && next.repo === query.repo && next.mode === query.mode) void hits.refetch();
            else search(next);
            remove.reset();
          }}
        >
          <div className="ar-file-search">
            <label>
              {nl ? "Zoekmethode" : "Search mode"}
              <NativeSelect value={mode} onChange={(e) => setMode(e.target.value)}>
                <NativeSelectOption value="glob">{nl ? "Bestandsnaam" : "File name"}</NativeSelectOption>
                <NativeSelectOption value="quick">{nl ? "Pad of SHA-256" : "Path or SHA-256"}</NativeSelectOption>
              </NativeSelect>
            </label>
            <label>
              {nl ? "Zoekterm" : "Query"}
              <Input
                key={mode}
                name="name"
                required
                maxLength={512}
                placeholder={mode === "glob" ? "*.zip" : "SHA-256"}
                defaultValue={initial.mode === mode ? initial.name : mode === "glob" ? "*" : ""}
                pattern=".*\S.*"
              />
            </label>
            <label>
              Repository
              <Input
                name="repo"
                defaultValue={initial.repo}
                pattern="[a-zA-Z0-9][a-zA-Z0-9._\-]{0,254}"
                placeholder={nl ? "Alle repositories" : "All repositories"}
              />
            </label>
            <Button type="submit" disabled={hits.isFetching}>
              <Search />
              {nl ? "Zoeken" : "Search"}
            </Button>
          </div>
        </form>
      </FormSectionCard>
      <div className="ar-box">
        <header className="ar-line">
          <h2>{nl ? "Bestanden" : "Files"}</h2>
          <Badge variant="outline">
            {query.repo || (nl ? "Alle repositories" : "All repositories")} · {query.name}
          </Badge>
        </header>
        {hits.isPending ? (
          <Loading />
        ) : hits.isError ? (
          <div className="ar-pad">
            <ErrorState error={hits.error} onRetry={() => void hits.refetch()} />
            <p>{nl ? "Probeer een specifiekere zoekterm." : "Try a more specific query."}</p>
          </div>
        ) : !hits.data.length ? (
          <div className="ar-blank">
            <FileBox />
            <p>{nl ? "Geen bestanden gevonden" : "No matching files"}</p>
          </div>
        ) : (
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Repository</TableHead>
                <TableHead>{nl ? "Pad" : "Path"}</TableHead>
                <TableHead>Bytes</TableHead>
                <TableHead>Status</TableHead>
                <TableHead>{nl ? "Acties" : "Actions"}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {hits.data.map((hit) => {
                const path = hit.path?.replace(/^\//, "") ?? "",
                  repo = hit.repo ?? "",
                  sha256 = hit.sha256;
                const valid = validPath(path) && validPath(repo);
                return (
                  <TableRow key={hit.uri}>
                    <TableCell>{repo}</TableCell>
                    <TableCell className="max-w-sm whitespace-normal break-all">
                      <span className="font-medium">{path}</span>
                      {sha256 && (
                        <details className="mt-1 text-xs text-muted-foreground">
                          <summary className="cursor-pointer">SHA-256 · {sha256.slice(0, 12)}…</summary>
                          <code>{sha256}</code>
                        </details>
                      )}
                    </TableCell>
                    <TableCell>{hit.size}</TableCell>
                    <TableCell>
                      <Badge
                        className={hit.downloadable ? "ar-released" : ""}
                        variant={hit.quarantine === "rejected" ? "destructive" : "secondary"}
                      >
                        {hit.downloadable && <PackageCheck />}
                        {hit.quarantine ?? "—"}
                      </Badge>
                    </TableCell>
                    <TableCell>
                      <div className="flex items-center gap-2">
                        {valid && hit.downloadable !== false && (
                          <Button asChild size="sm" variant="outline">
                            <a
                              href={buildUrl(artifactoryPaths.file(repo, path))}
                              download
                              aria-label={"Download " + path}
                            >
                              <Download />
                              Download
                            </a>
                          </Button>
                        )}
                        {valid && sha256 && me.data?.admin && (
                          <Button asChild size="sm" variant="outline">
                            <Link
                              to={"/admin/jobs?" + new URLSearchParams({ repository: repo, path, sha256 }).toString()}
                            >
                              <Workflow />
                              {nl ? "Taak" : "Job"}
                            </Link>
                          </Button>
                        )}
                        {valid && sha256 && allows(me.data, repo, "delete") && (
                          <ConfirmAction
                            label={nl ? "Verwijderen" : "Delete"}
                            subject={repo + "/" + path + " · " + sha256}
                            pending={remove.isPending}
                            action={() => remove.mutate({ repository: repo, path, sha256 })}
                          />
                        )}
                      </div>
                    </TableCell>
                  </TableRow>
                );
              })}
            </TableBody>
          </Table>
        )}
        {remove.isError && <ErrorState error={remove.error} />}
        {remove.isSuccess && (
          <p className="p-3" role="status">
            {remove.data.path} · {nl ? "Verwijderd" : "Deleted"}
          </p>
        )}
      </div>
      {canWrite && (
        <FormSectionCard title="Upload" icon={Upload}>
          <p className="ar-caption">
            {nl
              ? "Maximaal 1 GiB. Nieuwe bestanden wachten op een scan voordat ze beschikbaar zijn."
              : "Up to 1 GiB. New files require a scan before they become available."}
          </p>
          <form
            className="ar-form"
            onChange={() => {
              if (!deploy.isPending) deploy.reset();
            }}
            onSubmit={(e) => {
              e.preventDefault();
              deploy.mutate(new FormData(e.currentTarget));
            }}
          >
            <fieldset className="grid gap-3 sm:grid-cols-2" disabled={deploy.isPending}>
              <label>
                Repository
                <Input
                  required
                  name="repository"
                  defaultValue={initial.repo}
                  pattern="[a-zA-Z0-9][a-zA-Z0-9._\-]{0,254}"
                />
              </label>
              <label>
                {nl ? "Doelpad" : "Destination path"}
                <Input name="path" placeholder={nl ? "Bestandsnaam gebruiken" : "Use the file name"} />
              </label>
              <label>
                {nl ? "Bestand" : "File"}
                <Input required type="file" name="file" />
              </label>
              <Button type="submit" className="self-end justify-self-end">
                <Upload />
                Upload
              </Button>
            </fieldset>
            {deploy.isPending && <p role="status">{progress ? Math.round(progress * 100) + "%" : "SHA-256…"}</p>}
            {deploy.isError && <ErrorState error={deploy.error} />}
            {deploy.isSuccess && (
              <p role="status" className="break-all">
                {deploy.data.path} · {nl ? "Wacht op scan" : "Awaiting scan"} · SHA-256{" "}
                <code>{deploy.data.sha256}</code>
              </p>
            )}
          </form>
        </FormSectionCard>
      )}
    </section>
  );
}

function MyAccess() {
  const { locale } = useI18n();
  const nl = locale === "nl";
  const me = useQuery(myGrants);
  if (me.isPending) return <Loading />;
  if (me.isError) return <ErrorState error={me.error} onRetry={() => void me.refetch()} />;
  return (
    <section className="ar-stack">
      <PageHeading
        icon={<UserRound />}
        title={nl ? "Mijn toegang" : "My access"}
        description={
          nl ? "Je actuele account en effectieve repositoryrechten." : "Your account and effective repository grants."
        }
      />
      <MetadataPanel
        sections={[
          {
            title: "Account",
            icon: <Fingerprint />,
            fields: [
              { label: nl ? "Gebruiker" : "User", value: me.data.name, copyable: true },
              {
                label: nl ? "Rol" : "Role",
                value: me.data.admin ? (nl ? "Beheerder" : "Administrator") : nl ? "Gebruiker" : "User",
              },
            ],
          },
          {
            title: nl ? "Rechten" : "Permissions",
            icon: <ShieldCheck />,
            emptyState: me.data.admin
              ? nl
                ? "Volledige toegang tot alle repositories"
                : "Full access to every repository"
              : nl
                ? "Geen repositoryrechten"
                : "No repository grants",
            fields: me.data.admin
              ? []
              : me.data.grants.map((g) => ({ label: g.repository, value: g.actions.join(" · ") })),
          },
        ]}
      />
    </section>
  );
}

function ReaderCatalog() {
  const me = useQuery(myGrants);
  if (me.isPending) return <Loading />;
  if (me.isError) return <ErrorState error={me.error} />;
  const repos = (action: string) => me.data.grants.filter((g) => g.actions.includes(action)).map((g) => g.repository);
  return <ModelsPage admin={false} readable={repos("read")} writable={repos("write")} />;
}

export function NativeWorkspace({ admin }: { admin: boolean }) {
  const { pathname, search } = useLocation();
  const nl = useI18n().locale === "nl";
  if (/^\/(organizations|containers|container-builds|usage-logs)(\/|$)/.test(pathname)) return <Containers />;
  if (admin && pathname === "/admin/oidc") return <NativeIdentity />;
  if (admin && pathname === "/admin/supply-chain") return <SupplyChain />;
  if (admin && pathname === "/admin/jobs") return <Jobs />;
  if (admin && pathname === "/admin/models") return <ModelsPage />;
  if (pathname === "/models") return admin ? <ModelsPage /> : <ReaderCatalog />;
  if (pathname === "/profile") return <MyAccess />;
  if (
    ["/", "/search", "/artifacts", "/repositories"].includes(pathname) ||
    /^\/(artifacts|repositories)\//.test(pathname)
  ) {
    const raw = pathname.split("/").slice(2);
    const decode = (segment: string) => {
      try {
        return decodeURIComponent(segment);
      } catch {
        return segment;
      }
    };
    const repo = decode(raw.shift() ?? "");
    const q = raw.map(decode).join("/").replace(/\/$/, "") || new URLSearchParams(search).get("q") || "";
    if (repo !== "auto-trashcan")
      return <Registry key={pathname + search} initial={{ repo, name: q || "*", mode: q ? "quick" : "glob" }} />;
  }
  return (
    <div className="ar-blank" data-unavailable="true">
      <LockKeyhole />
      <h1>{nl ? "Niet beschikbaar op deze server" : "Unavailable on this server"}</h1>
      <Link to="/">{nl ? "Terug naar artefacten" : "Back to artifacts"}</Link>
    </div>
  );
}
