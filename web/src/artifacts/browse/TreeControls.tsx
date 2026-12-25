/**
 * The tree's own toolbar, under its name filter: the order of the
 * repositories and folders (size, file count, name or latest change; the
 * picked key again turns the direction around) and what it shows (the
 * classes of repository, one group per package type or one list, and
 * whether the repositories that hold nothing are listed).
 */
import { ArrowDown, ArrowUp } from "lucide-react";
import { Toggle } from "@indentia/ui/primitives/toggle";
import { ToggleGroup, ToggleGroupItem } from "@indentia/ui/primitives/toggle-group";
import { useI18n } from "../../i18n/i18n";
import type { MessageKey } from "../../i18n/messages";
import type { RepoClassName } from "../adapter";
import { firstDirection, SORT_KEYS, type Sort, type SortKey } from "./model";

const CLASSES: RepoClassName[] = ["local", "remote", "virtual", "federated"];

type Props = {
  sort: Sort;
  onSort: (sort: Sort) => void;
  /** Whether the server counts files and bytes: without, only the name orders. */
  counted: boolean;
  classes: RepoClassName[];
  onClasses: (classes: RepoClassName[]) => void;
  /** Repositories of each class (after the name filter). */
  classCounts: Record<RepoClassName, number>;
  grouped: boolean;
  onGrouped: (grouped: boolean) => void;
  hideEmpty: boolean;
  onHideEmpty: (hide: boolean) => void;
};

export function TreeControls({
  sort,
  onSort,
  counted,
  classes,
  onClasses,
  classCounts,
  grouped,
  onGrouped,
  hideEmpty,
  onHideEmpty,
}: Props) {
  const { t, locale } = useI18n();
  const pick = (key: SortKey) => onSort(key === sort.key ? { key, desc: !sort.desc } : { key, desc: firstDirection(key) });
  const Arrow = sort.desc ? ArrowDown : ArrowUp;
  // A class no repository has is left out, unless it is picked.
  const shown = CLASSES.filter((c) => classCounts[c] > 0 || classes.includes(c));

  return (
    <div className="mt-2 flex flex-col gap-1.5 text-xs">
      <div role="group" aria-label={t("artifacts.tree.sort")} className="flex gap-1">
        {SORT_KEYS.map((key) => {
          const active = sort.key === key;
          return (
            <button
              key={key}
              type="button"
              disabled={!counted && key !== "name"}
              aria-pressed={active}
              aria-label={
                active
                  ? t("artifacts.tree.sortActive", {
                      key: t(`artifacts.tree.sort.${key}` as MessageKey),
                      dir: t(sort.desc ? "artifacts.tree.sortDesc" : "artifacts.tree.sortAsc"),
                    })
                  : undefined
              }
              title={t("artifacts.tree.sortBy", {
                key: t(`artifacts.tree.sort.${key}` as MessageKey),
              })}
              onClick={() => pick(key)}
              className="inline-flex h-6 min-w-0 flex-auto items-center justify-center gap-0.5 rounded border px-1 text-[11px] hover:bg-accent/60 disabled:pointer-events-none disabled:opacity-40 aria-pressed:border-primary/60 aria-pressed:bg-accent aria-pressed:text-accent-foreground"
            >
              <span className="truncate">{t(`artifacts.tree.sort.${key}` as MessageKey)}</span>
              {active ? <Arrow aria-hidden className="size-3 shrink-0" /> : null}
            </button>
          );
        })}
      </div>
      <div className="flex flex-wrap gap-1">
        <ToggleGroup
          type="multiple"
          variant="outline"
          size="sm"
          spacing={4}
          value={classes}
          onValueChange={(v) => onClasses(CLASSES.filter((c) => v.includes(c)))}
          role="group"
          aria-label={t("artifacts.tree.show")}
          className="flex-wrap"
        >
          {shown.map((c) => (
            <ToggleGroupItem key={c} value={c} className="h-6 min-w-0 gap-1 px-1.5 text-xs">
              {t(`artifacts.class.${c}` as MessageKey)}
              <span className="tabular-nums text-muted-foreground">{classCounts[c].toLocaleString(locale)}</span>
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
        <Toggle variant="outline" size="sm" pressed={grouped} onPressedChange={onGrouped} className="h-6 min-w-0 px-1.5 text-xs">
          {t("artifacts.tree.grouped")}
        </Toggle>
        {counted ? (
          <Toggle
            variant="outline"
            size="sm"
            pressed={hideEmpty}
            onPressedChange={onHideEmpty}
            className="h-6 min-w-0 px-1.5 text-xs"
          >
            {t("artifacts.tree.hideEmpty")}
          </Toggle>
        ) : null}
      </div>
    </div>
  );
}
