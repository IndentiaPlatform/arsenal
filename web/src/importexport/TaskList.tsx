/**
 * The server's background tasks of one kind (`GET /artifactory/api/tasks`),
 * running first, polled while one of them or a request of `mutationKey` runs.
 * Used by repository import/export (task 3.9), system import/export and
 * maintenance (task 9.8).
 */
import { useIsMutating, useQuery } from "@tanstack/react-query";
import { RefreshCw } from "lucide-react";
import { useId } from "react";
import { ActivityFeed } from "@indentia/ui/ops/data";
import { ProgressBar } from "@indentia/ui/ops/kpi";
import { Button } from "@indentia/ui/primitives/button";
import { queries, type SystemTask } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { formatDate } from "../packages/PackagesPage";
import { FEED_STATUS, sortTasks, taskState, type TaskState } from "./model";

const STATE_KEYS: Record<TaskState, MessageKey> = {
  running: "transfer.task.running",
  queued: "transfer.task.queued",
  finished: "transfer.task.finished",
  failed: "transfer.task.failed",
  canceled: "transfer.task.canceled",
};

export function TaskList({
  filter,
  mutationKey,
  title,
  hint,
  others,
  empty,
}: {
  filter: (t: SystemTask) => boolean;
  mutationKey: readonly unknown[];
  title: string;
  hint: string;
  /** Hint when other tasks are left out; gets `{count}`. */
  others: (count: number) => string;
  empty: string;
}) {
  const { t, locale } = useI18n();
  const id = useId();
  const running = useIsMutating({ mutationKey }) > 0;
  const tasks = useQuery({
    ...queries.tasks(),
    // Follow long runs: poll while a request runs or the server lists an active task of this kind.
    refetchInterval: (q) =>
      running || (q.state.data ?? []).some((task) => filter(task) && ["running", "queued"].includes(taskState(task.state))) ? 2000 : false,
  });
  const list = sortTasks((tasks.data ?? []).filter(filter));
  const rest = (tasks.data ?? []).length - list.length;
  const label = (task: SystemTask) => task.description || task.type;

  let body;
  if (tasks.isPending) body = <Loading />;
  else if (tasks.isError) body = <ErrorState error={tasks.error} onRetry={() => void tasks.refetch()} />;
  else if (list.length === 0) body = <p className="text-sm text-muted-foreground">{empty}</p>;
  else {
    const withProgress = list.filter((task) => taskState(task.state) === "running" && typeof task.progress === "number");
    body = (
      <div className="flex flex-col gap-4">
        {withProgress.length > 0 ? (
          <div className="flex flex-col gap-3">
            {withProgress.map((task) => (
              <ProgressBar key={task.id} value={task.progress ?? 0} label={label(task)} tone="info" animated />
            ))}
          </div>
        ) : null}
        <ActivityFeed
          items={list.map((task) => {
            const state = taskState(task.state);
            return {
              id: task.id,
              label: label(task),
              status: FEED_STATUS[state],
              sublabel: [t(STATE_KEYS[state]), task.nodeId].filter(Boolean).join(" · "),
              time: task.started ? formatDate(task.started, locale) : undefined,
            };
          })}
        />
      </div>
    );
  }

  return (
    <section aria-labelledby={`${id}-h`} className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-2">
        <h2 id={`${id}-h`} className="text-lg font-semibold">
          {title}
        </h2>
        <Button type="button" variant="outline" size="sm" disabled={tasks.isFetching} onClick={() => void tasks.refetch()}>
          <RefreshCw aria-hidden="true" />
          {t("transfer.tasks.refresh")}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">{rest > 0 ? others(rest) : hint}</p>
      <div aria-live="polite">{body}</div>
    </section>
  );
}
