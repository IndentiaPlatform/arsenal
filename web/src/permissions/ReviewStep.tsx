/**
 * Review step of the permission editor (task 5.3): the resources with their
 * targets and patterns, and the effective actions of every principal.
 * Principals without any action are pointed out: they are not saved.
 */
import { Badge } from "@indentia/ui/primitives/badge";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { useI18n } from "../i18n/i18n";
import { ACTION_KEYS, TYPE_KEYS } from "./labels";
import { effectiveRows, enabledTypes, hasPatterns, type PermissionDraft } from "./model";

const dash = <span className="text-muted-foreground">—</span>;

export function ReviewStep({ draft }: { draft: PermissionDraft }) {
  const { t } = useI18n();
  const types = enabledTypes(draft);
  const rows = effectiveRows(draft);
  return (
    <div className="flex flex-col gap-4">
      <section aria-label={t("perms.review.resources")} className="flex flex-col gap-2">
        <h3 className="text-sm font-semibold">{t("perms.review.resources")}</h3>
        <dl className="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 text-sm">
          {types.map((type) => {
            const r = draft.resources[type];
            return (
              <div key={type} className="contents">
                <dt className="font-medium">{t(TYPE_KEYS[type])}</dt>
                <dd>
                  {r.targets.join(", ")}
                  {hasPatterns(type) ? (
                    <span className="text-muted-foreground">
                      {" · "}
                      {t("perms.review.patterns", { include: (r.include.length ? r.include : ["**"]).join(", "), exclude: r.exclude.join(", ") || "—" })}
                    </span>
                  ) : null}
                </dd>
              </div>
            );
          })}
        </dl>
      </section>
      <section aria-label={t("perms.review.effective")} className="flex flex-col gap-2">
        <h3 className="text-sm font-semibold">{t("perms.review.effective")}</h3>
        {rows.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("perms.review.nobody")}</p>
        ) : (
          <div className="overflow-x-auto rounded-md border">
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t("perms.review.principal")}</TableHead>
                  {types.map((type) => (
                    <TableHead key={type}>{t(TYPE_KEYS[type])}</TableHead>
                  ))}
                </TableRow>
              </TableHeader>
              <TableBody>
                {rows.map((row) => (
                  <TableRow key={`${row.kind}:${row.name}`}>
                    <TableHead scope="row">
                      <span className="font-medium">{row.name}</span>{" "}
                      <span className="text-xs text-muted-foreground">({t(row.kind === "users" ? "perms.kind.user" : "perms.kind.group")})</span>
                      {row.grants.length === 0 ? <span className="block text-xs text-destructive">{t("perms.review.dropped")}</span> : null}
                    </TableHead>
                    {types.map((type) => {
                      const g = row.grants.find((x) => x.type === type);
                      return (
                        <TableCell key={type}>
                          {g ? (
                            <span className="flex flex-wrap gap-1">
                              {g.actions.map((a) => (
                                <Badge key={a} variant="secondary">
                                  {t(ACTION_KEYS[a])}
                                </Badge>
                              ))}
                            </span>
                          ) : (
                            dash
                          )}
                        </TableCell>
                      );
                    })}
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
        )}
      </section>
    </div>
  );
}
