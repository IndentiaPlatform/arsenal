/**
 * Result table of one non-artifact search type (packages, builds, release
 * bundles): the hit linked to its page and one type-specific detail column.
 */
import { Link } from "react-router";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { withScope } from "../app/scope";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import type { SearchHit, SearchType } from "./model";
import { pushRecent } from "./recent";

const DETAIL_COLUMN: Record<SearchType, MessageKey> = {
  artifacts: "search.col.location",
  packages: "search.col.files",
  builds: "search.col.started",
  releaseBundles: "search.col.latest",
};

function Detail({ hit }: { hit: SearchHit }) {
  const { locale } = useI18n();
  if (!hit.detail) return null;
  if (hit.type === "builds") {
    const d = new Date(hit.detail);
    return <>{Number.isNaN(d.getTime()) ? hit.detail : d.toLocaleString(locale)}</>;
  }
  return <>{hit.detail}</>;
}

export function HitTable({
  hits,
  type,
  project,
  label,
}: {
  hits: SearchHit[];
  type: SearchType;
  project?: string;
  label: string;
}) {
  const { t } = useI18n();
  return (
    <Table aria-label={label}>
      <TableHeader>
        <TableRow>
          <TableHead>{t("search.col.name")}</TableHead>
          <TableHead>{t(DETAIL_COLUMN[type])}</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {hits.map((hit) => (
          <TableRow key={hit.id}>
            <TableCell className="font-medium">
              <Link
                className="text-primary hover:underline"
                to={withScope(hit.to, project)}
                onClick={() => pushRecent({ kind: "item", type: hit.type, label: hit.label, to: hit.to })}
              >
                {hit.label}
              </Link>
            </TableCell>
            <TableCell className="text-muted-foreground">
              <Detail hit={hit} />
            </TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  );
}
