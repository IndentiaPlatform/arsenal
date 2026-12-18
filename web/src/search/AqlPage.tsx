/**
 * `/search/aql?query=` (task 4.3): AQL editor with domain hints and example
 * queries, Run (button or Ctrl/Cmd+Enter), and the answer as a table built
 * from the returned fields or as raw JSON. `include`, `sort`, `offset` and
 * `limit` are part of the query; the server limits results to what the user
 * may read, so the page has no admin actions.
 */
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { useId, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { Link, useSearchParams } from "react-router";
import { DataTable } from "@indentia/ui/ops/data";
import { DocumentPreview } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Kbd, KbdGroup } from "@indentia/ui/primitives/kbd";
import { Label } from "@indentia/ui/primitives/label";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { Textarea } from "@indentia/ui/primitives/textarea";
import { ApiError, artifactory } from "../api";
import { withScope, useProjectScope } from "../app/scope";
import { PagePagination } from "../components/PagePagination";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { AQL_DOMAINS, AQL_EXAMPLES, aqlCell, aqlColumns, aqlDomain, isQueryError, type AqlDomain } from "./aql";
import { pageCount, PAGE_SIZE, parsePage } from "./artifactSearch";
import { EmptyBox } from "./ResultTable";

const DOMAIN_LABEL: Record<AqlDomain, MessageKey> = {
  items: "aql.domain.items",
  builds: "aql.domain.builds",
  entries: "aql.domain.entries",
  archives: "aql.domain.archives",
};

type Row = Record<string, unknown>;

export function AqlPage() {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const [project] = useProjectScope();
  const query = (params.get("query") ?? "").trim();
  const [draft, setDraft] = useState(query);
  const [seen, setSeen] = useState(query);
  if (seen !== query) {
    setSeen(query);
    setDraft(query);
  }
  const [missing, setMissing] = useState(false);
  const editor = useRef<HTMLTextAreaElement>(null);
  const hintId = useId();
  const errorId = useId();

  const result = useQuery({
    queryKey: ["aql", query],
    queryFn: ({ signal }) => artifactory.aql<Row>(query, signal),
    enabled: !!query,
    retry: false,
    placeholderData: keepPreviousData,
  });

  const run = () => {
    const text = draft.trim();
    if (!text) {
      setMissing(true);
      editor.current?.focus();
      return;
    }
    setMissing(false);
    if (text === query) {
      void result.refetch();
      return;
    }
    const next = new URLSearchParams(params);
    next.set("query", text);
    next.delete("page");
    setParams(next);
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    run();
  };
  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      run();
    }
  };
  const pickExample = (d: AqlDomain) => {
    setDraft(AQL_EXAMPLES[d]);
    setMissing(false);
    editor.current?.focus();
  };

  const domain = aqlDomain(draft);
  return (
    <section className="flex flex-col gap-6">
      <PageHeading
        title={t("aql.title")}
        description={t("aql.description")}
        actions={
          <Button asChild variant="outline" size="sm">
            <Link to={withScope("/search", project)}>{t("aql.back")}</Link>
          </Button>
        }
      />
      <form aria-label={t("aql.form")} onSubmit={submit} className="flex flex-col gap-3">
        <div className="flex flex-col gap-1.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <Label htmlFor="aql-query">{t("aql.query")}</Label>
            <span className="text-xs text-muted-foreground" aria-live="polite">
              {domain ? (
                <>
                  {t("aql.domain")} <Badge variant="secondary">{t(DOMAIN_LABEL[domain])}</Badge>
                </>
              ) : draft.trim() ? (
                t("aql.domain.unknown")
              ) : null}
            </span>
          </div>
          <Textarea
            id="aql-query"
            ref={editor}
            value={draft}
            onChange={(e) => {
              setDraft(e.target.value);
              if (missing) setMissing(false);
            }}
            onKeyDown={onKeyDown}
            rows={8}
            spellCheck={false}
            autoCapitalize="off"
            autoCorrect="off"
            placeholder={'items.find({"repo":"libs-release-local"})'}
            aria-describedby={missing ? `${hintId} ${errorId}` : hintId}
            aria-invalid={missing || undefined}
            className="font-mono text-sm"
          />
          <p id={hintId} className="text-xs text-muted-foreground">
            {t("aql.hint")}
          </p>
          {missing ? (
            <p id={errorId} className="text-sm text-destructive">
              {t("aql.required")}
            </p>
          ) : null}
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div role="group" aria-label={t("aql.examples")} className="flex flex-wrap items-center gap-2">
            <span className="text-sm text-muted-foreground" aria-hidden="true">
              {t("aql.examples")}
            </span>
            {AQL_DOMAINS.map((d) => (
              <Button key={d} type="button" variant="outline" size="sm" onClick={() => pickExample(d)} aria-label={t("aql.example", { domain: t(DOMAIN_LABEL[d]) })}>
                {t(DOMAIN_LABEL[d])}
              </Button>
            ))}
          </div>
          <div className="flex items-center gap-2">
            <KbdGroup aria-hidden="true" className="text-muted-foreground">
              <Kbd>Ctrl</Kbd>
              <Kbd>Enter</Kbd>
            </KbdGroup>
            <Button type="submit" aria-keyshortcuts="Control+Enter Meta+Enter" disabled={result.isFetching}>
              {t("aql.run")}
            </Button>
          </div>
        </div>
      </form>

      {!query ? (
        <EmptyBox title={t("aql.prompt.title")} description={t("aql.prompt.description")} />
      ) : result.isPending || (result.isFetching && result.isPlaceholderData) ? (
        <Loading />
      ) : result.isError ? (
        result.error instanceof ApiError && isQueryError(result.error.status) ? (
          <Alert variant="destructive" role="alert">
            <AlertTitle>{t("aql.invalid")}</AlertTitle>
            <AlertDescription>
              <span className="font-mono text-xs break-all">{result.error.message}</span>
            </AlertDescription>
          </Alert>
        ) : (
          <ErrorState error={result.error} onRetry={() => result.refetch()} />
        )
      ) : result.data.results.length === 0 ? (
        <EmptyBox title={t("aql.empty.title")} description={t("aql.empty.description")} />
      ) : (
        <AqlResults rows={result.data.results} total={result.data.range?.total} start={result.data.range?.start_pos ?? 0} raw={result.data} />
      )}
    </section>
  );
}

function AqlResults({ rows, total, start, raw }: { rows: Row[]; total?: number; start: number; raw: unknown }) {
  const { t } = useI18n();
  const [params] = useSearchParams();
  const [view, setView] = useState("table");
  const [zoom, setZoom] = useState(100);
  const columns: ColumnDef<Row>[] = aqlColumns(rows).map((field) => ({
    id: field,
    header: field,
    enableSorting: false,
    cell: ({ row }) => <span className="break-all">{aqlCell(row.original[field])}</span>,
  }));
  const pages = pageCount(rows.length);
  const page = parsePage(params.get("page"), pages);
  const from = (page - 1) * PAGE_SIZE;
  const shown = rows.slice(from, from + PAGE_SIZE);
  const json = JSON.stringify(raw, null, 2);
  return (
    <section aria-label={t("aql.results")} className="flex flex-col gap-2">
      <p className="text-sm text-muted-foreground" aria-live="polite">
        {t("aql.range", { from: start + 1, to: start + rows.length, count: total ?? start + rows.length })}
      </p>
      <Tabs value={view} onValueChange={setView}>
        <TabsList variant="line" aria-label={t("aql.view")}>
          <TabsTrigger value="table">{t("aql.view.table")}</TabsTrigger>
          <TabsTrigger value="json">{t("aql.view.json")}</TabsTrigger>
        </TabsList>
        <TabsContent value="table" className="flex flex-col gap-2 pt-2">
          <DataTable columns={columns} data={shown} getRowId={(_r, i) => String(from + i)} emptyLabel={t("aql.empty.title")} />
          <PagePagination page={page} pages={pages} label={t("aql.pagination")} />
        </TabsContent>
        <TabsContent value="json" className="pt-2">
          <DocumentPreview
            title={t("aql.view.json")}
            zoom={zoom}
            onZoomIn={() => setZoom((z) => Math.min(200, z + 10))}
            onZoomOut={() => setZoom((z) => Math.max(50, z - 10))}
            onFit={() => setZoom(100)}
            className="max-h-[32rem]"
          >
            <pre aria-label={t("aql.view.json")} tabIndex={0} className="w-full self-start whitespace-pre-wrap break-all font-mono" style={{ fontSize: `${(0.8125 * zoom) / 100}rem` }}>
              {json}
            </pre>
          </DocumentPreview>
        </TabsContent>
      </Tabs>
    </section>
  );
}
