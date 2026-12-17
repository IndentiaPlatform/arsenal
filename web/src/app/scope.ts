/**
 * Project scope: the header selector keeps it in the URL as `?project=<key>`
 * (absent means all projects), so every list page reads it from there and a
 * scoped URL can be shared.
 */
import { useCallback } from "react";
import { useSearchParams } from "react-router";

export const PROJECT_PARAM = "project";

export function useProjectScope(): [string | undefined, (project: string | undefined) => void] {
  const [params, setParams] = useSearchParams();
  const project = params.get(PROJECT_PARAM) || undefined;
  const setProject = useCallback(
    (next: string | undefined) => {
      setParams(
        (prev) => {
          const p = new URLSearchParams(prev);
          if (next) p.set(PROJECT_PARAM, next);
          else p.delete(PROJECT_PARAM);
          return p;
        },
        { replace: true },
      );
    },
    [setParams],
  );
  return [project, setProject];
}

/** `to` with the current project scope carried over. */
export function withScope(to: string, project: string | undefined): string {
  if (!project) return to;
  const [path, query = ""] = to.split("?");
  const p = new URLSearchParams(query);
  p.set(PROJECT_PARAM, project);
  return `${path}?${p.toString()}`;
}
