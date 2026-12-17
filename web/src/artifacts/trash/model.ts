/**
 * Trash can model. The trash can is the `auto-trashcan` repository, laid out
 * as `<repo>/<path>` of each deleted item; the server marks what it moves
 * there with `trash.*` properties (time in epoch milliseconds, who deleted
 * it, the original repository and path).
 */
import type { ItemProperties } from "../../api";
import { cleanTargetPath } from "../actions/model";
import { trimSlashes } from "../adapter";

export type TrashFacts = {
  /** Repository the item was deleted from. */
  repo: string;
  /** Path inside that repository ("" for a whole repository's deleted content). */
  path: string;
  deletedAt?: Date;
  deletedBy?: string;
};

const first = (props: ItemProperties, key: string) => props[key]?.find((v) => v.trim() !== "")?.trim();

/** Where an item of the trash can came from, when and by whom it was deleted. */
export function trashFacts(trashPath: string, props: ItemProperties = {}): TrashFacts {
  const rel = trimSlashes(trashPath);
  const at = rel.indexOf("/");
  const repo = first(props, "trash.originalRepository") ?? (at < 0 ? rel : rel.slice(0, at));
  const path = trimSlashes(first(props, "trash.originalPath") ?? (at < 0 ? "" : rel.slice(at + 1)));
  const time = first(props, "trash.time");
  const ms = time === undefined ? NaN : /^\d+$/.test(time) ? Number(time) : Date.parse(time);
  return {
    repo,
    path,
    deletedAt: Number.isNaN(ms) ? undefined : new Date(ms),
    deletedBy: first(props, "trash.deletedBy"),
  };
}

/** `repo/path` of where an item came from. */
export const originalLocation = (f: Pick<TrashFacts, "repo" | "path">) => (f.path ? `${f.repo}/${f.path}` : f.repo);

/**
 * The `to` of a restore to another place: a repository and a path inside it.
 * The path is required: restoring onto a repository root is refused.
 */
export function restoreTarget(repo: string, path: string): { to?: string; problem?: "repo" | "required" | "invalid" } {
  if (!repo) return { problem: "repo" };
  const p = cleanTargetPath(path);
  if (p.problem) return { problem: p.problem };
  return { to: `${repo}/${p.path}` };
}
