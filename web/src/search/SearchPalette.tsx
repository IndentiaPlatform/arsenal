/**
 * Ctrl/Cmd+K command palette: recent searches and opened results when the
 * input is empty, live results of every search type while typing.
 *
 * Composed from the `Command` + `Dialog` primitives instead of
 * `CommandDialog`/`CommandSearch` (UI-GAPS.md): results come from the server,
 * so cmdk's client-side filtering has to be switched off.
 */
import { useQueries } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { useNavigate } from "react-router";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandSeparator,
  CommandShortcut,
} from "@indentia/ui/primitives/command";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { queries } from "../api";
import { withScope } from "../app/scope";
import { useI18n } from "../i18n/i18n";
import { SCOPE_LABEL, SEARCH_TYPES, searchHref, TYPE_LABEL, type SearchHit, type SearchScope } from "./model";
import { clearRecent, pushRecent, readRecent, type RecentEntry } from "./recent";

export const PALETTE_MIN_CHARS = 2;
const PALETTE_HITS_PER_TYPE = 5;

function useDebounced<T>(value: T, ms: number): T {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const id = setTimeout(() => setDebounced(value), ms);
    return () => clearTimeout(id);
  }, [value, ms]);
  return debounced;
}

type Props = {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** The type picked in the header (or everything); its results come first. */
  type: SearchScope;
  project?: string;
};

export function SearchPalette({ open, onOpenChange, type, project }: Props) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [input, setInput] = useState("");
  const [recent, setRecent] = useState<RecentEntry[]>(readRecent);
  const query = useDebounced(input.trim(), 250);
  const active = query.length >= PALETTE_MIN_CHARS;
  const ordered = type === "all" ? [...SEARCH_TYPES] : [type, ...SEARCH_TYPES.filter((s) => s !== type)];
  const results = useQueries({
    queries: ordered.map((s) => ({ ...queries.search(s, query, project), enabled: open && active })),
  });

  const changeOpen = (next: boolean) => {
    if (next) setRecent(readRecent());
    else setInput("");
    onOpenChange(next);
  };

  const go = (entry: RecentEntry) => {
    setRecent(pushRecent(entry));
    changeOpen(false);
    navigate(entry.kind === "item" ? withScope(entry.to, project) : entry.to);
  };
  const openHit = (hit: SearchHit) => go({ kind: "item", type: hit.type, label: hit.label, to: hit.to });

  const typed = input.trim();
  return (
    <Dialog open={open} onOpenChange={changeOpen}>
      <DialogContent className="overflow-hidden p-0" showCloseButton={false}>
        <DialogHeader className="sr-only">
          <DialogTitle>{t("search.palette.title")}</DialogTitle>
          <DialogDescription>{t("search.palette.description")}</DialogDescription>
        </DialogHeader>
        <Command
          shouldFilter={false}
          label={t("search.palette.placeholder")}
          className="[&_[cmdk-group-heading]]:px-2 [&_[cmdk-group-heading]]:font-medium [&_[cmdk-group-heading]]:text-muted-foreground [&_[cmdk-item]]:px-2 [&_[cmdk-item]]:py-2"
        >
          <CommandInput value={input} onValueChange={setInput} placeholder={t("search.palette.placeholder")} />
          <CommandList className="max-h-[420px]">
            {typed.length === 0 ? (
              recent.length === 0 ? (
                <CommandEmpty>{t("search.palette.noRecent")}</CommandEmpty>
              ) : (
                <>
                  <CommandGroup heading={t("search.palette.recent")}>
                    {recent.map((r) => (
                      <CommandItem key={`${r.kind}:${r.to}`} value={`${r.kind}:${r.to}`} onSelect={() => go(r)}>
                        <span className="truncate">{r.kind === "query" ? `“${r.label}”` : r.label}</span>
                        <CommandShortcut>{t(SCOPE_LABEL[r.type])}</CommandShortcut>
                      </CommandItem>
                    ))}
                  </CommandGroup>
                  <CommandSeparator />
                  <CommandGroup>
                    <CommandItem
                      value="clear-recent"
                      onSelect={() => {
                        clearRecent();
                        setRecent([]);
                      }}
                    >
                      {t("search.palette.clearRecent")}
                    </CommandItem>
                  </CommandGroup>
                </>
              )
            ) : (
              <>
                <CommandGroup>
                  <CommandItem
                    value={`search-all:${typed}`}
                    onSelect={() => go({ kind: "query", type, label: typed, to: searchHref(type, typed, project) })}
                  >
                    {type === "all"
                      ? t("search.palette.searchEverywhere", { q: typed })
                      : t("search.palette.searchAll", { type: t(TYPE_LABEL[type]), q: typed })}
                    <CommandShortcut>↵</CommandShortcut>
                  </CommandItem>
                </CommandGroup>
                {typed.length < PALETTE_MIN_CHARS ? (
                  <p className="px-4 py-3 text-sm text-muted-foreground">{t("search.palette.minChars")}</p>
                ) : (
                  ordered.map((s, i) => {
                    const r = results[i];
                    const label = t(TYPE_LABEL[s]);
                    if (!active || r.isPending)
                      return (
                        <p key={s} role="status" className="px-4 py-2 text-sm text-muted-foreground">
                          {t("search.palette.loading", { type: label })}
                        </p>
                      );
                    if (r.isError)
                      return (
                        <p key={s} role="alert" className="px-4 py-2 text-sm text-destructive">
                          {t("search.palette.failed", { type: label, message: r.error.message })}
                        </p>
                      );
                    if (r.data.length === 0) return null;
                    return (
                      <CommandGroup key={s} heading={label}>
                        {r.data.slice(0, PALETTE_HITS_PER_TYPE).map((hit) => (
                          <CommandItem key={hit.id} value={hit.id} onSelect={() => openHit(hit)}>
                            <span className="truncate">{hit.label}</span>
                            {hit.detail && hit.type !== "packages" && hit.type !== "builds" ? (
                              <CommandShortcut className="truncate tracking-normal">{hit.detail}</CommandShortcut>
                            ) : null}
                          </CommandItem>
                        ))}
                      </CommandGroup>
                    );
                  })
                )}
              </>
            )}
          </CommandList>
        </Command>
      </DialogContent>
    </Dialog>
  );
}
