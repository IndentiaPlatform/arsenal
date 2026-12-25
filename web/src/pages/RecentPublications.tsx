import type { UseQueryResult } from "@tanstack/react-query";
import { ChevronDown, ChevronUp, Container, Package } from "lucide-react";
import { useState } from "react";
import { Link } from "react-router";
import type { RecentRelease, RecentReleases } from "../api";
import { withScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { versionUrl } from "../packages/model";
import "./RecentPublications.css";

const PREVIEW = 5;

function timestamp(iso: string, now: number, locale: string) {
  const date = new Date(iso);
  if (!Number.isFinite(date.getTime())) return "—";
  const minutes = Math.max(0, Math.floor((now - date.getTime()) / 60_000));
  const relative = new Intl.RelativeTimeFormat(locale, { style: "short" });
  const label = minutes < 1 ? (locale === "nl" ? "Zojuist" : "Just now")
    : minutes < 60 ? relative.format(-minutes, "minute")
    : minutes < 1440 ? relative.format(-Math.floor(minutes / 60), "hour")
    : date.toLocaleDateString(locale, { day: "numeric", month: "short", year: date.getFullYear() === new Date(now).getFullYear() ? undefined : "numeric" });
  return <time dateTime={iso} title={date.toLocaleString(locale)}>{label}</time>;
}

function ReleaseList({ images, rows, now, project }: {
  images?: boolean;
  rows: RecentRelease[];
  now: number;
  project?: string;
}) {
  const [expanded, setExpanded] = useState(false);
  const { locale } = useI18n();
  const nl = locale === "nl";
  const title = images ? (nl ? "Recente containerimages" : "Recent container images")
    : (nl ? "Recente pakketten" : "Recent packages");
  const empty = images ? (nl ? "Nog geen containerimages." : "No container images yet.")
    : (nl ? "Nog geen pakketten." : "No packages yet.");
  const Icon = images ? Container : Package;
  const Toggle = expanded ? ChevronUp : ChevronDown;
  return (
    <section className="ar-box ar-publications" aria-label={title} data-images={images}>
      <header className="ar-line">
        <h2><Icon aria-hidden="true" />{title}</h2>
        {rows.length > PREVIEW && (
          <button type="button" className="ar-more" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
            {expanded ? (nl ? "Minder" : "Show less") : (nl ? "Meer" : "Show more")}
            <Toggle aria-hidden="true" />
          </button>
        )}
      </header>
      {rows.length === 0 ? <p className="ar-pad">{empty}</p> : (
        <ol>
          {rows.slice(0, expanded ? rows.length : PREVIEW).map((row) => (
            <li key={JSON.stringify([row.type, row.name])}>
              <Link to={withScope(versionUrl(row.type, row.name, row.version), project)}>
                <span className="ar-publication-name" title={row.name}>{row.name}</span>
                <code title={row.version}>{row.version}</code>
                <span className="ar-publication-source">{row.typeLabel} · {row.repo}</span>
                {timestamp(row.modified, now, locale)}
              </Link>
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}

export function RecentPublications({ query, project }: { query: UseQueryResult<RecentReleases>; project?: string }) {
  const nl = useI18n().locale === "nl";
  if (query.isPending) return <Loading />;
  const data = query.data;
  return (
    <div>
      {query.isError && <ErrorState error={query.error} onRetry={() => void query.refetch()} />}
      {data && (
        <>
          <div className="ar-publication-lists">
            <ReleaseList rows={data.packages} now={query.dataUpdatedAt} project={project} />
            <ReleaseList images rows={data.images} now={query.dataUpdatedAt} project={project} />
          </div>
          {data.refreshing && <p role="status" className="ar-caption mt-2">
            {nl ? "De pakketindex wordt bijgewerkt…" : "Updating the package index…"}
          </p>}
        </>
      )}
    </div>
  );
}
