/**
 * `/admin/monitoring/logs` (task 9.6): tail a log file of a server node.
 * Choose the node (when there are several) and the log file, refresh every
 * few seconds or pause, refresh now and download what was read.
 *
 * `GET …/system/logs/config` lists files and nodes; `GET …/system/logs/data`
 * reads the end of a file and, given the size read so far, only what was
 * written since. The selection lives in the URL (`node`, `file`).
 */
import { useQuery } from "@tanstack/react-query";
import { Download, Pause, RefreshCw, ScrollText } from "lucide-react";
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { useSearchParams } from "react-router";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { ScrollArea } from "@indentia/ui/primitives/scroll-area";
import { Toggle } from "@indentia/ui/primitives/toggle";
import { systemLogs, type LogConfig } from "../api";
import { saveFile } from "../builds/RunTabs";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { message } from "../settings/shared";
import { appendLog, EMPTY_LOG, initialRefresh, logDownloadName, logFiles, logNodes, REFRESH_CHOICES, type LogView } from "./logsModel";

export const logConfigQuery = () => ({ queryKey: ["system", "logs", "config"] as const, queryFn: ({ signal }: { signal: AbortSignal }) => systemLogs.config(signal) });

export function SystemLogsPage() {
  const { t } = useI18n();
  const config = useQuery({ ...logConfigQuery(), staleTime: 0 });

  let body;
  if (config.isPending) body = <Loading />;
  else if (config.isError) body = <ErrorState error={config.error} onRetry={() => void config.refetch()} />;
  else if (logFiles(config.data).length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("logs.none")}</EmptyTitle>
          <EmptyDescription>{t("logs.none.hint")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    );
  else body = <LogViewer config={config.data} />;

  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("logs.title")} description={t("logs.description")} />
      {body}
    </section>
  );
}

function LogViewer({ config }: { config: LogConfig }) {
  const { t } = useI18n();
  const id = useId();
  const [params, setParams] = useSearchParams();
  const files = logFiles(config);
  const nodes = logNodes(config);
  const wantFile = params.get("file");
  const wantNode = params.get("node");
  const file = wantFile && files.includes(wantFile) ? wantFile : (files.find((f) => /service/i.test(f)) ?? files[0]);
  const node = wantNode && nodes.includes(wantNode) ? wantNode : nodes[0];
  const [every, setEvery] = useState(() => initialRefresh(config));
  const [paused, setPaused] = useState(false);

  const choose = (key: "file" | "node", value: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        p.set(key, value);
        return p;
      },
      { replace: true },
    );

  return (
    <div className="flex flex-col gap-3">
      <div role="group" aria-label={t("logs.controls")} className="flex flex-wrap items-end gap-3">
        {nodes.length > 1 ? (
          <Field className="w-auto">
            <FieldLabel htmlFor={`${id}-node`}>{t("logs.node")}</FieldLabel>
            <NativeSelect id={`${id}-node`} value={node} onChange={(e) => choose("node", e.target.value)}>
              {nodes.map((n) => (
                <NativeSelectOption key={n} value={n}>
                  {n}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Field>
        ) : null}
        <Field className="w-auto">
          <FieldLabel htmlFor={`${id}-file`}>{t("logs.file")}</FieldLabel>
          <NativeSelect id={`${id}-file`} value={file} onChange={(e) => choose("file", e.target.value)}>
            {files.map((f) => (
              <NativeSelectOption key={f} value={f}>
                {f}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </Field>
        <Field className="w-auto">
          <FieldLabel htmlFor={`${id}-every`}>{t("logs.every")}</FieldLabel>
          <NativeSelect id={`${id}-every`} value={String(every)} onChange={(e) => setEvery(Number(e.target.value))}>
            {REFRESH_CHOICES.map((s) => (
              <NativeSelectOption key={s} value={String(s)}>
                {s === 0 ? t("logs.every.off") : t("logs.every.seconds", { n: s })}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </Field>
        <Toggle variant="outline" pressed={paused} onPressedChange={setPaused} disabled={every === 0} aria-label={t("logs.pause")}>
          <Pause aria-hidden="true" />
          {t("logs.pause")}
        </Toggle>
      </div>
      {nodes.length === 1 ? <p className="text-sm text-muted-foreground">{t("logs.singleNode", { node: nodes[0] })}</p> : null}
      <LogTail key={`${node ?? ""}\u0000${file}`} node={node} file={file} every={paused ? 0 : every} paused={paused} downloadName={logDownloadName(file, nodes.length > 1 ? node : undefined)} />
    </div>
  );
}

function LogTail({ node, file, every, paused, downloadName }: { node?: string; file: string; every: number; paused: boolean; downloadName: string }) {
  const { t, locale } = useI18n();
  const [view, setView] = useState<LogView>(EMPTY_LOG);
  const [read, setRead] = useState<{ loading: boolean; error?: unknown; at?: Date }>({ loading: true });
  const viewRef = useRef<LogView>(EMPTY_LOG);
  const busy = useRef(false);
  const alive = useRef(true);
  const stick = useRef(true);
  const box = useRef<HTMLDivElement>(null);
  const viewport = () => box.current?.querySelector<HTMLElement>("[data-slot=scroll-area-viewport]") ?? null;

  const fetchMore = useCallback(async () => {
    if (busy.current) return;
    busy.current = true;
    try {
      const data = await systemLogs.data(file, viewRef.current.size, node);
      if (!alive.current) return;
      const vp = viewport();
      stick.current = !vp || vp.scrollHeight - vp.scrollTop - vp.clientHeight < 24;
      const next = appendLog(viewRef.current, data);
      viewRef.current = next;
      setView(next);
      setRead({ loading: false, at: new Date() });
    } catch (e) {
      if (alive.current) setRead((r) => ({ ...r, loading: false, error: e }));
    } finally {
      busy.current = false;
    }
  }, [file, node]);

  useEffect(() => {
    alive.current = true;
    void fetchMore();
    return () => {
      alive.current = false;
    };
  }, [fetchMore]);

  useEffect(() => {
    if (!every) return;
    const h = setInterval(() => void fetchMore(), every * 1000);
    return () => clearInterval(h);
  }, [every, fetchMore]);

  // The scrolling element is inside the library's ScrollArea: make it reachable by keyboard and name it.
  useEffect(() => {
    const vp = viewport();
    if (!vp) return;
    vp.tabIndex = 0;
    vp.setAttribute("role", "region");
    vp.setAttribute("aria-label", t("logs.content", { file }));
  }, [t, file, read.loading, read.at]);

  // Follow the end of the log while the reader is at the bottom.
  useLayoutEffect(() => {
    const vp = viewport();
    if (vp && stick.current) vp.scrollTop = vp.scrollHeight;
  }, [view]);

  if (read.loading && !read.at) return <Loading />;
  if (!read.at) return <ErrorState error={read.error} onRetry={() => void fetchMore()} />;

  const lines = view.text ? view.text.split("\n").length - (view.text.endsWith("\n") ? 1 : 0) : 0;
  const time = read.at.toLocaleTimeString(locale === "nl" ? "nl-NL" : "en-GB");
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-2">
        <p role="status" className="mr-auto text-sm text-muted-foreground">
          {paused ? t("logs.paused", { time }) : t("logs.updated", { time })} · {t("logs.lines", { n: lines })}
          {view.trimmed ? ` · ${t("logs.trimmed")}` : ""}
        </p>
        <Button type="button" variant="outline" size="sm" onClick={() => void fetchMore()}>
          <RefreshCw aria-hidden="true" />
          {t("logs.refresh")}
        </Button>
        <Button type="button" variant="outline" size="sm" disabled={!view.text} onClick={() => saveFile(new Blob([view.text], { type: "text/plain" }), downloadName)}>
          <Download aria-hidden="true" />
          {t("logs.download")}
        </Button>
      </div>
      {read.error ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{t("logs.readFailed", { reason: message(read.error) })}</AlertDescription>
        </Alert>
      ) : null}
      <div ref={box}>
        <ScrollArea className="h-[60vh] rounded-md border bg-muted/30">
          {view.text ? (
            <pre className="p-3 font-mono text-xs leading-5 whitespace-pre-wrap break-all">{view.text}</pre>
          ) : (
            <p className="flex items-center gap-2 p-6 text-sm text-muted-foreground">
              <ScrollText aria-hidden="true" className="size-4" />
              {t("logs.empty")}
            </p>
          )}
        </ScrollArea>
      </div>
    </div>
  );
}
