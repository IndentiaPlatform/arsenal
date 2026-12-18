/**
 * `/admin/import-export/system` (task 9.8): export the whole system
 * (configuration, security, repositories and their content) to a folder on
 * the server, or import a full system export from one. Long runs are followed
 * in the server's tasks list.
 */
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { FolderInput, FolderOutput } from "lucide-react";
import { useId, useState } from "react";
import { useSearchParams } from "react-router";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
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
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { maintenance, queries, type SystemExportRequest, type SystemImportRequest } from "../api";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { isSystemTransferTask } from "../maintenance/model";
import { SwitchField, TextField } from "../repositories/fields";
import { message, StatusLine } from "../settings/shared";
import { ServerLog } from "./ImportExportPage";
import { serverPathProblem, type PathProblem } from "./model";
import { TaskList } from "./TaskList";

const SYSTEM_TRANSFER = ["system-transfer"] as const;
const PATH_KEYS: Record<PathProblem, MessageKey> = {
  required: "transfer.path.required",
  absolute: "transfer.path.absolute",
  parent: "transfer.path.parent",
};

export function SystemTransferPage() {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const tab = params.get("tab") === "import" ? "import" : "export";
  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("sysTransfer.title")} description={t("sysTransfer.description")} />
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
        <TabsList variant="line" aria-label={t("sysTransfer.tabs")}>
          <TabsTrigger value="export">{t("transfer.export")}</TabsTrigger>
          <TabsTrigger value="import">{t("transfer.import")}</TabsTrigger>
        </TabsList>
        <TabsContent value="export" className="pt-2">
          <SystemExportForm />
        </TabsContent>
        <TabsContent value="import" className="pt-2">
          <SystemImportForm />
        </TabsContent>
      </Tabs>
      <TaskList
        filter={isSystemTransferTask}
        mutationKey={SYSTEM_TRANSFER}
        title={t("sysTransfer.tasks")}
        hint={t("transfer.tasks.hint")}
        others={(count) => t("transfer.tasks.others", { count })}
        empty={t("sysTransfer.tasks.empty")}
      />
    </section>
  );
}

export function useSystemTransfer<V>(fn: (v: V) => Promise<string>) {
  const client = useQueryClient();
  return useMutation({
    mutationKey: SYSTEM_TRANSFER,
    mutationFn: fn,
    onSettled: () => void client.invalidateQueries({ queryKey: queries.tasks().queryKey }),
  });
}

/** Result line, refusal and the server's log of a run. */
function RunResult({ run, pending, done }: { run: { isError: boolean; isSuccess: boolean; error: unknown; data?: string }; pending: string; done: string }) {
  return (
    <>
      <StatusLine text={pending || (run.isSuccess ? done : "")} />
      {run.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{message(run.error)}</AlertDescription>
        </Alert>
      ) : null}
      {run.isSuccess ? <ServerLog text={run.data} /> : null}
    </>
  );
}

function SystemExportForm() {
  const { t } = useI18n();
  const id = useId();
  const [path, setPath] = useState("");
  const [opts, setOpts] = useState({
    includeMetadata: true,
    createArchive: false,
    excludeContent: false,
    m2: false,
    verbose: false,
    failOnError: true,
  });
  const [touched, setTouched] = useState(false);
  const run = useSystemTransfer(maintenance.exportSystem);
  const problem = serverPathProblem(path);
  const flag = (k: keyof typeof opts) => (v: boolean) => {
    run.reset();
    setOpts((o) => ({ ...o, [k]: v }));
  };

  return (
    <FormSectionCard icon={FolderOutput} title={t("sysTransfer.export.card")} description={t("sysTransfer.export.description")}>
      <form
        noValidate
        aria-label={t("sysTransfer.export.card")}
        className="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          setTouched(true);
          if (problem || run.isPending) return;
          const body: SystemExportRequest = {
            exportPath: path.trim(),
            ...opts,
            failIfEmpty: false,
            bypassFiltering: false,
          };
          run.mutate(body);
        }}
      >
        <TextField
          id={`${id}-path`}
          label={t("sysTransfer.export.path")}
          value={path}
          onChange={(v) => {
            run.reset();
            setPath(v);
          }}
          hint={t("sysTransfer.export.path.hint")}
          error={touched && problem ? t(PATH_KEYS[problem]) : undefined}
        />
        <div className="flex flex-col gap-1">
          <SwitchField
            id={`${id}-meta`}
            label={t("transfer.metadata")}
            hint={t("sysTransfer.export.metadata.hint")}
            checked={opts.includeMetadata}
            onChange={flag("includeMetadata")}
          />
          <SwitchField
            id={`${id}-archive`}
            label={t("sysTransfer.export.archive")}
            hint={t("sysTransfer.export.archive.hint")}
            checked={opts.createArchive}
            onChange={flag("createArchive")}
          />
          <SwitchField
            id={`${id}-content`}
            label={t("sysTransfer.export.excludeContent")}
            hint={t("sysTransfer.export.excludeContent.hint")}
            checked={opts.excludeContent}
            onChange={flag("excludeContent")}
          />
          <SwitchField id={`${id}-m2`} label={t("transfer.export.m2")} hint={t("transfer.export.m2.hint")} checked={opts.m2} onChange={flag("m2")} />
          <SwitchField
            id={`${id}-fail`}
            label={t("sysTransfer.failOnError")}
            hint={t("sysTransfer.failOnError.hint")}
            checked={opts.failOnError}
            onChange={flag("failOnError")}
          />
          <SwitchField id={`${id}-verbose`} label={t("transfer.verbose")} hint={t("transfer.verbose.hint")} checked={opts.verbose} onChange={flag("verbose")} />
        </div>
        <RunResult
          run={run}
          pending={run.isPending ? t("sysTransfer.export.pending") : ""}
          done={run.variables ? t("sysTransfer.export.done", { path: run.variables.exportPath }) : ""}
        />
        <div className="flex justify-end">
          <Button type="submit" disabled={run.isPending}>
            <FolderOutput aria-hidden="true" />
            {run.isPending ? t("transfer.export.running") : t("sysTransfer.export.button")}
          </Button>
        </div>
      </form>
    </FormSectionCard>
  );
}

function SystemImportForm() {
  const { t } = useI18n();
  const id = useId();
  const [path, setPath] = useState("");
  const [opts, setOpts] = useState({
    includeMetadata: true,
    verbose: false,
    failOnError: true,
  });
  const [touched, setTouched] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const run = useSystemTransfer(maintenance.importSystem);
  const problem = serverPathProblem(path);
  const flag = (k: keyof typeof opts) => (v: boolean) => {
    run.reset();
    setOpts((o) => ({ ...o, [k]: v }));
  };

  return (
    <FormSectionCard icon={FolderInput} title={t("sysTransfer.import.card")} description={t("sysTransfer.import.description")}>
      <form
        noValidate
        aria-label={t("sysTransfer.import.card")}
        className="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          setTouched(true);
          if (problem || run.isPending) return;
          run.reset();
          setConfirm(true);
        }}
      >
        <Alert role="note">
          <AlertTitle>{t("sysTransfer.import.warning.title")}</AlertTitle>
          <AlertDescription>{t("sysTransfer.import.warning")}</AlertDescription>
        </Alert>
        <TextField
          id={`${id}-path`}
          label={t("sysTransfer.import.path")}
          value={path}
          onChange={(v) => {
            run.reset();
            setPath(v);
          }}
          hint={t("sysTransfer.import.path.hint")}
          error={touched && problem ? t(PATH_KEYS[problem]) : undefined}
        />
        <div className="flex flex-col gap-1">
          <SwitchField
            id={`${id}-meta`}
            label={t("transfer.metadata")}
            hint={t("transfer.import.metadata.hint")}
            checked={opts.includeMetadata}
            onChange={flag("includeMetadata")}
          />
          <SwitchField
            id={`${id}-fail`}
            label={t("sysTransfer.failOnError")}
            hint={t("sysTransfer.failOnError.hint")}
            checked={opts.failOnError}
            onChange={flag("failOnError")}
          />
          <SwitchField id={`${id}-verbose`} label={t("transfer.verbose")} hint={t("transfer.verbose.hint")} checked={opts.verbose} onChange={flag("verbose")} />
        </div>
        <RunResult
          run={run}
          pending={run.isPending ? t("sysTransfer.import.pending") : ""}
          done={run.variables ? t("sysTransfer.import.done", { path: run.variables.importPath }) : ""}
        />
        <div className="flex justify-end">
          <Button type="submit" disabled={run.isPending}>
            <FolderInput aria-hidden="true" />
            {run.isPending ? t("transfer.import.running") : t("sysTransfer.import.button")}
          </Button>
        </div>
      </form>
      <AlertDialog open={confirm} onOpenChange={setConfirm}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("sysTransfer.import.confirm.title", { path: path.trim() })}</AlertDialogTitle>
            <AlertDialogDescription>{t("sysTransfer.import.warning")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                const body: SystemImportRequest = {
                  importPath: path.trim(),
                  ...opts,
                  failIfEmpty: false,
                };
                run.mutate(body);
              }}
            >
              {t("sysTransfer.import.button")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </FormSectionCard>
  );
}
