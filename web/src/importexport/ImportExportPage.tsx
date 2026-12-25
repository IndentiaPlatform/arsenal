/**
 * `/admin/import-export/repositories` (task 3.9): export a local or federated
 * repository to a folder on the server, import a server folder into one or
 * every repository, and follow long runs in the server's tasks list.
 */
import { useMutation, useQuery, useQueryClient, type UseQueryResult } from "@tanstack/react-query";
import { FolderInput, FolderOutput } from "lucide-react";
import { useId, useState, type ReactNode } from "react";
import { useSearchParams } from "react-router";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@indentia/ui/primitives/alert-dialog";
import { Button } from "@indentia/ui/primitives/button";
import {
  Combobox,
  ComboboxContent,
  ComboboxEmpty,
  ComboboxInput,
  ComboboxItem,
  ComboboxList,
} from "@indentia/ui/primitives/combobox";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { artifactory, queries, type Page, type RepositorySummary } from "../api";
import { useProjectScope } from "../app/scope";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { TextField, SwitchField } from "../repositories/fields";
import { message, StatusLine } from "../settings/shared";
import { exportTarget, isTransferTask, serverPathProblem, transferRepositories, type PathProblem } from "./model";
import { TaskList } from "./TaskList";

const TRANSFER = ["transfer"] as const;
const TABS = ["export", "import"] as const;
type Tab = (typeof TABS)[number];
/** The import target "every repository, by sub-folder". */
const ALL = "";

const PATH_KEYS: Record<PathProblem, MessageKey> = {
  required: "transfer.path.required",
  absolute: "transfer.path.absolute",
  parent: "transfer.path.parent",
};

type ReposQuery = UseQueryResult<Page<RepositorySummary>>;

export function ImportExportPage() {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  // Export is offered only when this server routes it; import is then the only tab.
  const canExport = served("POST /artifactory/api/artifactexport/repository");
  const tabs = TABS.filter((v) => v !== "export" || canExport);
  const tab: Tab = params.get("tab") === "import" || !canExport ? "import" : "export";
  const [project] = useProjectScope();
  const repos = useQuery(queries.repositories(project ? { project } : {}));

  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("transfer.title")} description={t("transfer.description")} />
      <Tabs
        value={tab}
        onValueChange={(v) =>
          setParams(
            (p) => {
              if (v === "export") p.delete("tab");
              else p.set("tab", v);
              return p;
            },
            { replace: true },
          )
        }
      >
        <TabsList variant="line" aria-label={t("transfer.tabs")}>
          {tabs.map((v) => (
            <TabsTrigger key={v} value={v}>
              {t(v === "export" ? "transfer.export" : "transfer.import")}
            </TabsTrigger>
          ))}
        </TabsList>
        {canExport ? (
          <TabsContent value="export" className="pt-2">
            <ExportForm repos={repos} />
          </TabsContent>
        ) : null}
        <TabsContent value="import" className="pt-2">
          <ImportForm repos={repos} />
        </TabsContent>
      </Tabs>
      <TaskList
        filter={isTransferTask}
        mutationKey={TRANSFER}
        title={t("transfer.tasks")}
        hint={t("transfer.tasks.hint")}
        others={(count) => t("transfer.tasks.others", { count })}
        empty={t("transfer.tasks.empty")}
      />
    </section>
  );
}

/** Combobox of repository keys, labelled by a visible label. `allLabel` adds the "every repository" choice. */
function RepoPicker({
  id,
  label,
  hint,
  repos,
  value,
  onChange,
  allLabel,
  error,
}: {
  id: string;
  label: string;
  hint?: string;
  repos: RepositorySummary[];
  value: string;
  onChange: (v: string) => void;
  allLabel?: string;
  error?: string;
}) {
  const { t } = useI18n();
  const types = new Map(repos.map((r) => [r.key, r.packageType]));
  const items = [...(allLabel !== undefined ? [ALL] : []), ...repos.map((r) => r.key)];
  const text = (v: string) => (v === ALL ? (allLabel ?? "") : v);
  const described = error ? `${id}-err` : hint ? `${id}-hint` : undefined;
  return (
    <Field data-invalid={!!error}>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <Combobox<string> items={items} value={value} onValueChange={(v: string | null) => onChange(v ?? ALL)} itemToStringLabel={text}>
        <ComboboxInput id={id} placeholder={t("transfer.repo.placeholder")} aria-invalid={error ? true : undefined} aria-describedby={described} />
        <ComboboxContent>
          <ComboboxEmpty>{t("transfer.repo.none")}</ComboboxEmpty>
          <ComboboxList>
            {(item: string) => (
              <ComboboxItem key={item || "__all"} value={item}>
                <span>{text(item)}</span>
                {types.get(item) ? <span className="ml-auto text-xs text-muted-foreground">{types.get(item)}</span> : null}
              </ComboboxItem>
            )}
          </ComboboxList>
        </ComboboxContent>
      </Combobox>
      {error ? <FieldError id={`${id}-err`}>{error}</FieldError> : hint ? <FieldDescription id={`${id}-hint`}>{hint}</FieldDescription> : null}
    </Field>
  );
}

/** The server's answer of a finished run, kept readable and scrollable. */
export function ServerLog({ text }: { text: string | undefined }) {
  const { t } = useI18n();
  const id = useId();
  if (!text?.trim()) return null;
  return (
    <section aria-labelledby={id} className="flex flex-col gap-1">
      <h3 id={id} className="text-sm font-medium">
        {t("transfer.log")}
      </h3>
      <pre tabIndex={0} className="max-h-64 overflow-auto rounded-md border bg-muted/40 p-3 font-mono text-xs whitespace-pre-wrap">
        {text.trim()}
      </pre>
    </section>
  );
}

/** Loading, error and "nothing to pick" states of the repository list, or the form. */
function ReposGate({ repos, children }: { repos: ReposQuery; children: (list: RepositorySummary[]) => ReactNode }) {
  const { t } = useI18n();
  if (repos.isPending) return <Loading />;
  if (repos.isError) return <ErrorState error={repos.error} onRetry={() => void repos.refetch()} />;
  const list = transferRepositories(repos.data.items);
  if (list.length === 0) return <p className="text-sm text-muted-foreground">{t("transfer.repos.empty")}</p>;
  return <>{children(list)}</>;
}

function useTransfer<V>(fn: (v: V) => Promise<string>) {
  const client = useQueryClient();
  return useMutation({
    mutationKey: TRANSFER,
    mutationFn: fn,
    onSettled: () => void client.invalidateQueries({ queryKey: queries.tasks().queryKey }),
  });
}

function ExportForm({ repos }: { repos: ReposQuery }) {
  const { t } = useI18n();
  const id = useId();
  const [repo, setRepo] = useState("");
  const [path, setPath] = useState("");
  const [includeMetadata, setIncludeMetadata] = useState(true);
  const [m2, setM2] = useState(false);
  const [verbose, setVerbose] = useState(false);
  const [touched, setTouched] = useState(false);
  const run = useTransfer(artifactory.exportRepository);

  const pathProblem = serverPathProblem(path);
  const repoMissing = !repo;
  const show = (bad: boolean) => touched && bad;
  const target = repo && !pathProblem ? exportTarget(path, repo) : "";

  return (
    <FormSectionCard icon={FolderOutput} title={t("transfer.export.card")} description={t("transfer.export.description")}>
      <ReposGate repos={repos}>
        {(list) => (
          <form
            noValidate
            aria-label={t("transfer.export.card")}
            className="flex flex-col gap-4"
            onSubmit={(e) => {
              e.preventDefault();
              setTouched(true);
              if (pathProblem || repoMissing || run.isPending) return;
              run.mutate({ repository: repo, exportPath: path.trim(), includeMetadata, m2, verbose });
            }}
          >
            <RepoPicker
              id={`${id}-repo`}
              label={t("transfer.export.repo")}
              hint={t("transfer.export.repo.hint")}
              repos={list}
              value={repo}
              onChange={(v) => {
                run.reset();
                setRepo(v);
              }}
              error={show(repoMissing) ? t("transfer.repo.required") : undefined}
            />
            <TextField
              id={`${id}-path`}
              label={t("transfer.export.path")}
              value={path}
              onChange={(v) => {
                run.reset();
                setPath(v);
              }}
              hint={target ? t("transfer.export.path.target", { path: target }) : t("transfer.export.path.hint")}
              error={show(Boolean(pathProblem)) && pathProblem ? t(PATH_KEYS[pathProblem]) : undefined}
            />
            <div className="flex flex-col gap-1">
              <SwitchField id={`${id}-meta`} label={t("transfer.metadata")} hint={t("transfer.export.metadata.hint")} checked={includeMetadata} onChange={setIncludeMetadata} />
              <SwitchField id={`${id}-m2`} label={t("transfer.export.m2")} hint={t("transfer.export.m2.hint")} checked={m2} onChange={setM2} />
              <SwitchField id={`${id}-verbose`} label={t("transfer.verbose")} hint={t("transfer.verbose.hint")} checked={verbose} onChange={setVerbose} />
            </div>
            <StatusLine
              text={
                run.isPending
                  ? t("transfer.export.pending", { key: repo })
                  : run.isSuccess
                    ? t("transfer.export.done", { key: run.variables.repository, path: exportTarget(run.variables.exportPath, run.variables.repository) })
                    : ""
              }
            />
            {run.isError ? (
              <Alert variant="destructive" role="alert">
                <AlertDescription>{message(run.error)}</AlertDescription>
              </Alert>
            ) : null}
            {run.isSuccess ? <ServerLog text={run.data} /> : null}
            <div className="flex justify-end">
              <Button type="submit" disabled={run.isPending}>
                <FolderOutput aria-hidden="true" />
                {run.isPending ? t("transfer.export.running") : t("transfer.export.button")}
              </Button>
            </div>
          </form>
        )}
      </ReposGate>
    </FormSectionCard>
  );
}

function ImportForm({ repos }: { repos: ReposQuery }) {
  const { t } = useI18n();
  const id = useId();
  const [repo, setRepo] = useState(ALL);
  const [path, setPath] = useState("");
  const [metadata, setMetadata] = useState(true);
  const [verbose, setVerbose] = useState(false);
  const [touched, setTouched] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const run = useTransfer(artifactory.importRepositories);

  const pathProblem = serverPathProblem(path);
  const into = repo || t("transfer.import.all");
  const doneInto = run.variables ? run.variables.repo || t("transfer.import.all") : "";

  return (
    <FormSectionCard icon={FolderInput} title={t("transfer.import.card")} description={t("transfer.import.description")}>
      <ReposGate repos={repos}>
        {(list) => (
          <form
            noValidate
            aria-label={t("transfer.import.card")}
            className="flex flex-col gap-4"
            onSubmit={(e) => {
              e.preventDefault();
              setTouched(true);
              if (pathProblem || run.isPending) return;
              run.reset();
              setConfirm(true);
            }}
          >
            <TextField
              id={`${id}-path`}
              label={t("transfer.import.path")}
              value={path}
              onChange={(v) => {
                run.reset();
                setPath(v);
              }}
              hint={t("transfer.import.path.hint")}
              error={touched && pathProblem ? t(PATH_KEYS[pathProblem]) : undefined}
            />
            <RepoPicker
              id={`${id}-repo`}
              label={t("transfer.import.repo")}
              hint={repo ? t("transfer.import.repo.one") : t("transfer.import.repo.all")}
              repos={list}
              value={repo}
              onChange={(v) => {
                run.reset();
                setRepo(v);
              }}
              allLabel={t("transfer.import.all")}
            />
            <div className="flex flex-col gap-1">
              <SwitchField id={`${id}-meta`} label={t("transfer.metadata")} hint={t("transfer.import.metadata.hint")} checked={metadata} onChange={setMetadata} />
              <SwitchField id={`${id}-verbose`} label={t("transfer.verbose")} hint={t("transfer.verbose.hint")} checked={verbose} onChange={setVerbose} />
            </div>
            <StatusLine
              text={
                run.isPending
                  ? t("transfer.import.pending", { into })
                  : run.isSuccess
                    ? t("transfer.import.done", { path: run.variables.path, into: doneInto })
                    : ""
              }
            />
            {run.isError ? (
              <Alert variant="destructive" role="alert">
                <AlertDescription>{message(run.error)}</AlertDescription>
              </Alert>
            ) : null}
            {run.isSuccess ? <ServerLog text={run.data} /> : null}
            <div className="flex justify-end">
              <Button type="submit" disabled={run.isPending}>
                <FolderInput aria-hidden="true" />
                {run.isPending ? t("transfer.import.running") : t("transfer.import.button")}
              </Button>
            </div>
          </form>
        )}
      </ReposGate>
      <AlertDialog open={confirm} onOpenChange={setConfirm}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("transfer.import.confirm.title", { path: path.trim(), into })}</AlertDialogTitle>
            <AlertDialogDescription>{repo ? t("transfer.import.confirm.one") : t("transfer.import.confirm.all")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction onClick={() => run.mutate({ path: path.trim(), repo: repo || undefined, metadata, verbose })}>
              {t("transfer.import.button")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </FormSectionCard>
  );
}
