/** react-query options of the stages and lifecycle admin page (task 8.6). After a change invalidate `stageKeys.all` and `["lifecycle"]`. */
import { queryOptions } from "@tanstack/react-query";
import { stages } from "../api";

export const stageKeys = {
  all: ["stages"] as const,
  list: (project?: string) => ["stages", "list", project ?? null] as const,
  one: (name: string, project?: string) => ["stages", "one", project ?? null, name] as const,
};

export const stageList = (project?: string) => queryOptions({ queryKey: stageKeys.list(project), queryFn: ({ signal }) => stages.list(project, signal) });
export const stageOne = (name: string, project?: string) =>
  queryOptions({ queryKey: stageKeys.one(name, project), queryFn: ({ signal }) => stages.get(name, project, signal) });
