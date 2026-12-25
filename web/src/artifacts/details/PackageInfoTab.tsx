import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { formatBytes } from "@indentia/ui/file-browser";
import { DataTable, MetadataPanel, type MetadataField } from "@indentia/ui/ops/data";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { queries, type PypiFile } from "../../api";
import { ErrorState, Loading } from "../../components/State";
import { useI18n } from "../../i18n/i18n";
import type { MessageKey } from "../../i18n/messages";
import { formatFields, PROPERTY_PREFIX, pypiCoordinates, splitDebianFields, type FormatField, type InfoFormat } from "./packageModel";

export const infoTabLabel = (format: InfoFormat): MessageKey => `artifacts.tab.package.${format}` as MessageKey;

const text = (v: string | null | undefined) => (v && v.trim() ? v : undefined);
const field = (label: string, value: string | null | undefined): MetadataField[] => {
  const v = text(value);
  return v ? [{ label, value: v }] : [];
};

const valuesCell = (values: string[]) =>
  values.length > 1 ? (
    <span className="flex flex-wrap gap-1">
      {values.map((v, i) => (
        <Badge key={`${v}-${i}`} variant="secondary">
          {v}
        </Badge>
      ))}
    </span>
  ) : (
    <span className="break-all">{values[0] ?? ""}</span>
  );

function PypiInfo({ repo, path, storageRepo }: { repo: string; path: string; storageRepo: string }) {
  const { t } = useI18n();
  const props = useQuery(queries.properties(storageRepo, path));
  const coords = props.data ? pypiCoordinates(path, props.data) : undefined;
  const info = useQuery({
    ...queries.pypiVersion(repo, coords?.name ?? "", coords?.version ?? ""),
    enabled: !!coords,
  });

  if (props.isPending) return <Loading />;
  if (props.isError) return <ErrorState error={props.error} onRetry={() => props.refetch()} />;
  if (!coords) return <p className="text-sm text-muted-foreground">{t("artifacts.pkg.noCoordinates")}</p>;
  if (info.isPending) return <Loading />;
  if (info.isError) return <ErrorState error={info.error} onRetry={() => info.refetch()} />;

  const i = info.data.info;
  const requires = i.requires_dist?.filter(Boolean) ?? [];
  const fileColumns: ColumnDef<PypiFile, unknown>[] = [
    { accessorKey: "filename", header: t("artifacts.pkg.file"), cell: ({ row }) => <span className="break-all">{row.original.filename}</span> },
    { accessorKey: "packagetype", header: t("artifacts.pkg.fileType") },
    {
      accessorKey: "size",
      header: t("artifacts.pkg.size"),
      meta: { align: "right" },
      cell: ({ row }) => (row.original.size !== undefined ? formatBytes(row.original.size) : "—"),
    },
  ];
  return (
    <div className="flex flex-col gap-3">
      <MetadataPanel
        sections={[
          {
            id: "pypi",
            title: t("artifacts.pkg.metadata"),
            fields: [
              { label: t("artifacts.pkg.name"), value: i.name },
              { label: t("artifacts.pkg.version"), value: i.version },
              ...field(t("artifacts.pkg.summary"), i.summary),
              ...field(t("artifacts.pkg.requiresPython"), i.requires_python),
              ...field(t("artifacts.pkg.license"), i.license),
              ...field(t("artifacts.pkg.author"), i.author),
              ...(text(i.home_page) ? [{ label: t("artifacts.pkg.homePage"), value: i.home_page!, href: i.home_page! }] : []),
            ],
          },
        ]}
      />
      <section aria-label={t("artifacts.pkg.requires")} className="flex flex-col gap-1 px-3">
        <h3 className="text-xs font-medium text-muted-foreground">{t("artifacts.pkg.requires")}</h3>
        {requires.length ? (
          <ul className="flex flex-col gap-0.5 font-mono text-xs">
            {requires.map((r) => (
              <li key={r}>{r}</li>
            ))}
          </ul>
        ) : (
          <p className="text-sm text-muted-foreground">{t("artifacts.pkg.requiresNone")}</p>
        )}
      </section>
      {info.data.urls?.length ? (
        <section aria-label={t("artifacts.pkg.files")} className="flex flex-col gap-1">
          <h3 className="px-3 text-xs font-medium text-muted-foreground">{t("artifacts.pkg.files")}</h3>
          <DataTable columns={fileColumns} data={info.data.urls} getRowId={(r) => r.filename} density="compact" />
        </section>
      ) : null}
    </div>
  );
}

function PropertyInfo({ format, path, storageRepo }: { format: Exclude<InfoFormat, "pypi">; path: string; storageRepo: string }) {
  const { t } = useI18n();
  const props = useQuery(queries.properties(storageRepo, path));
  if (props.isPending) return <Loading />;
  if (props.isError) return <ErrorState error={props.error} onRetry={() => props.refetch()} />;

  const all = formatFields(props.data, PROPERTY_PREFIX[format]);
  const { control, failure } = format === "debian" ? splitDebianFields(all) : { control: all, failure: undefined };
  const columns: ColumnDef<FormatField, unknown>[] = [
    { accessorKey: "label", header: t("artifacts.pkg.field") },
    { id: "values", header: t("artifacts.pkg.value"), cell: ({ row }) => valuesCell(row.original.values) },
  ];
  return (
    <div className="flex flex-col gap-3">
      {failure ? (
        <Alert variant="destructive">
          <AlertTitle>{t("artifacts.pkg.debFailure")}</AlertTitle>
          <AlertDescription>{failure}</AlertDescription>
        </Alert>
      ) : null}
      {control.length || !failure ? (
        <DataTable
          columns={columns}
          data={control}
          getRowId={(r) => r.key}
          density="compact"
          emptyLabel={t("artifacts.pkg.empty", { format: t(infoTabLabel(format)) })}
        />
      ) : null}
    </div>
  );
}

/**
 * Package-type info tab of a file: PyPI metadata from the JSON API; Debian,
 * CRAN, Helm and Conda metadata from the properties the repository records
 * when it indexes the file (Debian also shows an indexing failure).
 */
export function PackageInfoTab({
  format,
  repo,
  storageRepo,
  path,
}: {
  format: InfoFormat;
  /** Repository the user browses (the PyPI API resolves through it). */
  repo: string;
  /** Repository that stores the file (`<remote>-cache` for remotes). */
  storageRepo: string;
  path: string;
}) {
  const { t } = useI18n();
  return (
    <section aria-label={t(infoTabLabel(format))} className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t(format === "pypi" ? "artifacts.pkg.hint.pypi" : "artifacts.pkg.hint.props")}</p>
      {format === "pypi" ? (
        <PypiInfo repo={repo} path={path} storageRepo={storageRepo} />
      ) : (
        <PropertyInfo format={format} path={path} storageRepo={storageRepo} />
      )}
    </section>
  );
}
