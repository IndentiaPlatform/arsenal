/**
 * Advanced panel of `/search` (task 4.2): one form per kind of criteria
 * (properties, checksum, coordinates, dates, archive entry, usage). A form
 * that passes its checks hands its criteria to `onSearch`, which keeps them
 * in the URL.
 */
import { Plus, X } from "lucide-react";
import { useId, useState, type FormEvent, type ReactNode } from "react";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { Button } from "@indentia/ui/primitives/button";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Switch } from "@indentia/ui/primitives/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import {
  ADVANCED_TABS,
  ALGO_LABEL,
  CHECKSUM_ALGOS,
  DATE_FIELDS,
  GAVC_KEYS,
  tabOf,
  validateAdvanced,
  type AdvancedQuery,
  type AdvancedTab,
  type ChecksumAlgo,
  type DateField,
  type Gavc,
} from "./advancedSearch";

type Draft = {
  props: [string, string][];
  algo: ChecksumAlgo;
  sum: string;
  bad: boolean;
  gavc: Gavc;
  field: DateField;
  from: string;
  to: string;
  entry: string;
  since: string;
};

function draftOf(q: AdvancedQuery | undefined): Draft {
  const d: Draft = { props: [["", ""]], algo: "sha256", sum: "", bad: false, gavc: {}, field: "created", from: "", to: "", entry: "", since: "" };
  if (!q) return d;
  switch (q.kind) {
    case "prop":
      return { ...d, props: q.props.length ? q.props : d.props };
    case "checksum":
      return { ...d, algo: q.algo, sum: q.sum };
    case "badChecksum":
      return { ...d, algo: q.algo, bad: true };
    case "gavc":
      return { ...d, gavc: { g: q.g, a: q.a, v: q.v, c: q.c } };
    case "dates":
      return { ...d, field: q.field, from: q.from ?? "", to: q.to ?? "" };
    case "archive":
      return { ...d, entry: q.entry };
    case "usage":
      return { ...d, since: q.since };
  }
}

function queryOf(tab: AdvancedTab, d: Draft): AdvancedQuery {
  const trim = (s: string | undefined) => s?.trim() || undefined;
  switch (tab) {
    case "prop":
      return { kind: "prop", props: d.props.map(([k, v]) => [k.trim(), v.trim()] as [string, string]).filter(([k, v]) => k || v) };
    case "checksum":
      return d.bad ? { kind: "badChecksum", algo: d.algo === "md5" ? "md5" : "sha1" } : { kind: "checksum", algo: d.algo, sum: d.sum.trim().toLowerCase() };
    case "gavc":
      return { kind: "gavc", g: trim(d.gavc.g), a: trim(d.gavc.a), v: trim(d.gavc.v), c: trim(d.gavc.c) };
    case "dates":
      return { kind: "dates", field: d.field, from: trim(d.from), to: trim(d.to) };
    case "archive":
      return { kind: "archive", entry: d.entry.trim() };
    case "usage":
      return { kind: "usage", since: d.since.trim() };
  }
}

const TAB_LABEL: Record<AdvancedTab, MessageKey> = {
  prop: "search.adv.tab.prop",
  checksum: "search.adv.tab.checksum",
  gavc: "search.adv.tab.gavc",
  dates: "search.adv.tab.dates",
  archive: "search.adv.tab.archive",
  usage: "search.adv.tab.usage",
};
const GAVC_LABEL: Record<(typeof GAVC_KEYS)[number], MessageKey> = {
  g: "search.adv.gavc.g",
  a: "search.adv.gavc.a",
  v: "search.adv.gavc.v",
  c: "search.adv.gavc.c",
};

export function AdvancedSearchPanel({ current, onSearch }: { current?: AdvancedQuery; onSearch: (query: AdvancedQuery) => void }) {
  const { t } = useI18n();
  const id = useId();
  const [tab, setTab] = useState<AdvancedTab>(current ? tabOf(current.kind) : "prop");
  const [draft, setDraft] = useState<Draft>(() => draftOf(current));
  const [error, setError] = useState<{ tab: AdvancedTab; key: MessageKey }>();
  const set = (patch: Partial<Draft>) => setDraft((d) => ({ ...d, ...patch }));
  const errorId = `${id}-error`;
  const invalid = (which: AdvancedTab) => (error?.tab === which ? { "aria-invalid": true, "aria-describedby": errorId } : {});

  const submit = (which: AdvancedTab) => (e: FormEvent) => {
    e.preventDefault();
    const query = queryOf(which, draft);
    const problem = validateAdvanced(query);
    setError(problem ? { tab: which, key: problem } : undefined);
    if (!problem) onSearch(query);
  };

  const form = (which: AdvancedTab, children: ReactNode) => (
    <TabsContent value={which}>
      <form noValidate onSubmit={submit(which)} aria-label={t(TAB_LABEL[which])} className="flex flex-col gap-4 pt-3">
        {children}
        {error?.tab === which ? <FieldError id={errorId}>{t(error.key)}</FieldError> : null}
        <div>
          <Button type="submit">{t("search.submit")}</Button>
        </div>
      </form>
    </TabsContent>
  );

  const setProp = (i: number, at: 0 | 1, value: string) =>
    set({ props: draft.props.map((p, j) => (j === i ? ((at === 0 ? [value, p[1]] : [p[0], value]) as [string, string]) : p)) });

  return (
    <FormSectionCard title={t("search.adv.title")} description={t("search.adv.description")}>
      <Tabs value={tab} onValueChange={(v) => setTab(v as AdvancedTab)}>
        <TabsList aria-label={t("search.adv.tabs")} className="flex-wrap">
          {ADVANCED_TABS.map((k) => (
            <TabsTrigger key={k} value={k}>
              {t(TAB_LABEL[k])}
            </TabsTrigger>
          ))}
        </TabsList>

        {form(
          "prop",
          <>
            <FieldDescription>{t("search.adv.prop.hint")}</FieldDescription>
            <ol className="flex flex-col gap-2">
              {draft.props.map(([k, v], i) => (
                <li key={i} className="flex flex-wrap items-center gap-2">
                  <Input
                    aria-label={t("search.adv.prop.key", { n: i + 1 })}
                    placeholder={t("search.adv.prop.keyPlaceholder")}
                    value={k}
                    onChange={(e) => setProp(i, 0, e.target.value)}
                    className="w-56"
                    {...invalid("prop")}
                  />
                  <span aria-hidden="true">=</span>
                  <Input
                    aria-label={t("search.adv.prop.value", { n: i + 1 })}
                    placeholder={t("search.adv.prop.valuePlaceholder")}
                    value={v}
                    onChange={(e) => setProp(i, 1, e.target.value)}
                    className="w-56"
                    {...invalid("prop")}
                  />
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label={t("search.adv.prop.remove", { n: i + 1 })}
                    title={t("search.adv.prop.remove", { n: i + 1 })}
                    disabled={draft.props.length === 1}
                    onClick={() => set({ props: draft.props.filter((_, j) => j !== i) })}
                  >
                    <X aria-hidden="true" />
                  </Button>
                </li>
              ))}
            </ol>
            <div>
              <Button type="button" variant="outline" size="sm" onClick={() => set({ props: [...draft.props, ["", ""]] })}>
                <Plus aria-hidden="true" />
                {t("search.adv.prop.add")}
              </Button>
            </div>
          </>,
        )}

        {form(
          "checksum",
          <>
            <Field orientation="horizontal">
              <Switch
                id={`${id}-bad`}
                checked={draft.bad}
                onCheckedChange={(bad) => set({ bad, algo: bad && draft.algo === "sha256" ? "sha1" : draft.algo })}
              />
              <FieldLabel htmlFor={`${id}-bad`}>{t("search.adv.checksum.bad")}</FieldLabel>
            </Field>
            <div className="flex flex-wrap items-end gap-3">
              <Field className="w-40">
                <FieldLabel htmlFor={`${id}-algo`}>{t("search.adv.checksum.algo")}</FieldLabel>
                <NativeSelect id={`${id}-algo`} value={draft.algo} onChange={(e) => set({ algo: e.target.value as ChecksumAlgo })}>
                  {CHECKSUM_ALGOS.filter((a) => !draft.bad || a !== "sha256").map((a) => (
                    <NativeSelectOption key={a} value={a}>
                      {ALGO_LABEL[a]}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              </Field>
              {draft.bad ? null : (
                <Field className="min-w-72 flex-1">
                  <FieldLabel htmlFor={`${id}-sum`}>{t("search.adv.checksum.value")}</FieldLabel>
                  <Input
                    id={`${id}-sum`}
                    className="font-mono"
                    spellCheck={false}
                    autoComplete="off"
                    value={draft.sum}
                    onChange={(e) => set({ sum: e.target.value })}
                    {...invalid("checksum")}
                  />
                </Field>
              )}
            </div>
            <FieldDescription>{t(draft.bad ? "search.adv.checksum.badHint" : "search.adv.checksum.hint")}</FieldDescription>
          </>,
        )}

        {form(
          "gavc",
          <>
            <div className="grid gap-3 sm:grid-cols-2">
              {GAVC_KEYS.map((k) => (
                <Field key={k}>
                  <FieldLabel htmlFor={`${id}-${k}`}>{t(GAVC_LABEL[k])}</FieldLabel>
                  <Input
                    id={`${id}-${k}`}
                    value={draft.gavc[k] ?? ""}
                    onChange={(e) => set({ gavc: { ...draft.gavc, [k]: e.target.value } })}
                    {...(k === "g" || k === "a" ? invalid("gavc") : {})}
                  />
                </Field>
              ))}
            </div>
            <FieldDescription>{t("search.adv.gavc.hint")}</FieldDescription>
          </>,
        )}

        {form(
          "dates",
          <div className="flex flex-wrap items-end gap-3">
            <Field className="w-48">
              <FieldLabel htmlFor={`${id}-field`}>{t("search.adv.dates.field")}</FieldLabel>
              <NativeSelect id={`${id}-field`} value={draft.field} onChange={(e) => set({ field: e.target.value as DateField })}>
                {DATE_FIELDS.map((f) => (
                  <NativeSelectOption key={f} value={f}>
                    {t(`search.adv.dates.field.${f}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>
            <Field className="w-44">
              <FieldLabel htmlFor={`${id}-from`}>{t("search.adv.dates.from")}</FieldLabel>
              <Input id={`${id}-from`} type="date" value={draft.from} max={draft.to || undefined} onChange={(e) => set({ from: e.target.value })} {...invalid("dates")} />
            </Field>
            <Field className="w-44">
              <FieldLabel htmlFor={`${id}-to`}>{t("search.adv.dates.to")}</FieldLabel>
              <Input id={`${id}-to`} type="date" value={draft.to} min={draft.from || undefined} onChange={(e) => set({ to: e.target.value })} {...invalid("dates")} />
            </Field>
          </div>,
        )}

        {form(
          "archive",
          <Field>
            <FieldLabel htmlFor={`${id}-entry`}>{t("search.adv.archive.entry")}</FieldLabel>
            <Input id={`${id}-entry`} className="max-w-md" value={draft.entry} onChange={(e) => set({ entry: e.target.value })} {...invalid("archive")} />
            <FieldDescription>{t("search.adv.archive.hint")}</FieldDescription>
          </Field>,
        )}

        {form(
          "usage",
          <Field className="w-56">
            <FieldLabel htmlFor={`${id}-since`}>{t("search.adv.usage.since")}</FieldLabel>
            <Input id={`${id}-since`} type="date" value={draft.since} onChange={(e) => set({ since: e.target.value })} {...invalid("usage")} />
            <FieldDescription>{t("search.adv.usage.hint")}</FieldDescription>
          </Field>,
        )}
      </Tabs>
    </FormSectionCard>
  );
}
