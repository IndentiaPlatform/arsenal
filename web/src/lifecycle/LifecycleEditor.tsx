/**
 * The lifecycle of the current scope (task 8.6): its promote stages in order
 * with the release stage last. **Edit** turns the list into an editor: move a
 * stage up or down, detach it, attach a stage of the scope, then Save
 * (`PATCH /access/api/v2/lifecycle`). Every move is a labelled button, so the
 * order can be changed by keyboard; focus follows the moved stage.
 */
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { ArrowDown, ArrowUp, Pencil, Plus, Unlink } from "lucide-react";
import { useLayoutEffect, useRef, useState } from "react";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemMedia, ItemTitle } from "@indentia/ui/primitives/item";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { stages } from "../api";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { messageOf } from "../users/UserSheet";
import { attachable, moveStage, sameOrder, type StageRow } from "./model";
import { stageKeys } from "./queries";

type FocusTarget = { name: string; action: "up" | "down" | "detach" } | "attach";

export function LifecycleEditor({
  project,
  order,
  release,
  rows,
  onSaved,
}: {
  project?: string;
  /** Promote stages of the lifecycle in order, without the release stage. */
  order: string[];
  release: string;
  /** The scope's stages (for scope badges and attaching); empty while they load or when they failed. */
  rows: StageRow[];
  onSaved: (message: string) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [draft, setDraft] = useState<string[]>();
  const [pick, setPick] = useState("");
  // Where focus goes after the next render (a moved, attached or detached stage).
  const focusNext = useRef<FocusTarget>(undefined);
  const buttons = useRef(new Map<string, HTMLButtonElement | null>());
  const attachRef = useRef<HTMLSelectElement>(null);
  const editRef = useRef<HTMLButtonElement>(null);
  const editing = draft !== undefined;
  const shown = draft ?? order;
  const free = editing ? attachable(rows, shown) : [];
  const selected = free.includes(pick) ? pick : (free[0] ?? "");

  useLayoutEffect(() => {
    const target = focusNext.current;
    if (!target) return;
    focusNext.current = undefined;
    if (target === "attach") attachRef.current?.focus();
    else buttons.current.get(`${target.name}:${target.action}`)?.focus();
  });

  const save = useMutation({
    mutationFn: (next: string[]) => stages.updateLifecycle({ promote_stages: next }, project),
    onSuccess: async () => {
      await Promise.all([client.invalidateQueries({ queryKey: ["lifecycle"] }), client.invalidateQueries({ queryKey: stageKeys.all })]);
      setDraft(undefined);
      onSaved(t("lifecycle.saved"));
      requestAnimationFrame(() => editRef.current?.focus());
    },
  });

  const start = () => {
    save.reset();
    setDraft([...order]);
  };
  const cancel = () => {
    save.reset();
    setDraft(undefined);
    requestAnimationFrame(() => editRef.current?.focus());
  };
  const move = (index: number, by: -1 | 1) => {
    const next = moveStage(shown, index, by);
    setDraft(next);
    const at = index + by;
    // Keep focus on the same button; at an end (button disabled) use the other direction.
    const action = by === -1 ? (at === 0 ? "down" : "up") : at === next.length - 1 ? "up" : "down";
    focusNext.current = { name: shown[index], action: next.length > 1 ? action : "detach" };
  };
  const detach = (name: string) => {
    setDraft(shown.filter((n) => n !== name));
    focusNext.current = "attach";
  };
  const attach = () => {
    if (!selected) return;
    setDraft([...shown, selected]);
    setPick("");
    focusNext.current = { name: selected, action: "detach" };
  };

  const scopeOf = (name: string) => rows.find((r) => r.name === name)?.scope;
  const refFor = (name: string, action: string) => (el: HTMLButtonElement | null) => {
    buttons.current.set(`${name}:${action}`, el);
  };

  const stageItem = (name: string, index: number, last: boolean) => {
    const scope = scopeOf(name);
    return (
      <Item key={name} role="listitem" variant="outline" size="sm" aria-label={t("lifecycle.position", { n: index + 1, name })}>
        <ItemMedia>
          <span className="tabular-nums text-sm text-muted-foreground" aria-hidden="true">
            {index + 1}
          </span>
        </ItemMedia>
        <ItemContent>
          <ItemTitle>
            {name}
            {last ? <Badge variant="default">{t("lifecycle.releaseStage")}</Badge> : null}
            {scope ? <Badge variant={scope === "project" ? "default" : "secondary"}>{t(`lifecycle.scope.${scope}` as MessageKey)}</Badge> : null}
          </ItemTitle>
          {last ? <ItemDescription>{t("lifecycle.releaseStage.hint")}</ItemDescription> : null}
        </ItemContent>
        {editing && !last ? (
          <ItemActions>
            <Button ref={refFor(name, "up")} type="button" variant="ghost" size="icon" aria-label={t("lifecycle.moveUp", { name })} disabled={index === 0} onClick={() => move(index, -1)}>
              <ArrowUp aria-hidden="true" />
            </Button>
            <Button
              ref={refFor(name, "down")}
              type="button"
              variant="ghost"
              size="icon"
              aria-label={t("lifecycle.moveDown", { name })}
              disabled={index === shown.length - 1}
              onClick={() => move(index, 1)}
            >
              <ArrowDown aria-hidden="true" />
            </Button>
            <Button ref={refFor(name, "detach")} type="button" variant="ghost" size="icon" aria-label={t("lifecycle.detach", { name })} onClick={() => detach(name)}>
              <Unlink aria-hidden="true" />
            </Button>
          </ItemActions>
        ) : null}
      </Item>
    );
  };

  const headingId = "lifecycle-order-heading";
  return (
    <section aria-labelledby={headingId} className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id={headingId} className="text-lg font-semibold">
          {project ? t("lifecycle.lifecycle.project", { project }) : t("lifecycle.lifecycle.global")}
        </h2>
        {editing ? null : (
          <Button ref={editRef} type="button" variant="outline" onClick={start}>
            <Pencil aria-hidden="true" />
            {t("lifecycle.edit")}
          </Button>
        )}
      </div>
      <p className="text-sm text-muted-foreground">{t(editing ? "lifecycle.edit.hint" : "lifecycle.lifecycle.hint")}</p>
      {shown.length === 0 ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyTitle>{t("lifecycle.lifecycle.empty")}</EmptyTitle>
            <EmptyDescription>{t("lifecycle.lifecycle.empty.hint")}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : null}
      <ItemGroup role="list" aria-label={t("lifecycle.order")} className="gap-2">
        {shown.map((name, i) => stageItem(name, i, false))}
        {stageItem(release, shown.length, true)}
      </ItemGroup>
      {editing ? (
        <div className="flex flex-col gap-3 rounded-md border p-3">
          <div className="flex flex-wrap items-end gap-2">
            <Field className="w-64">
              <FieldLabel htmlFor="lifecycle-attach">{t("lifecycle.attach.label")}</FieldLabel>
              <NativeSelect
                ref={attachRef}
                id="lifecycle-attach"
                className="w-full"
                value={selected}
                disabled={free.length === 0}
                aria-describedby="lifecycle-attach-hint"
                onChange={(e) => setPick(e.target.value)}
              >
                {free.length === 0 ? <NativeSelectOption value="">{t("lifecycle.attach.none")}</NativeSelectOption> : null}
                {free.map((n) => (
                  <NativeSelectOption key={n} value={n}>
                    {n}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>
            <Button type="button" variant="outline" onClick={attach} disabled={!selected}>
              <Plus aria-hidden="true" />
              {t("lifecycle.attach")}
            </Button>
          </div>
          <p id="lifecycle-attach-hint" className="text-xs text-muted-foreground">
            {t("lifecycle.attach.hint")}
          </p>
          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{messageOf(save.error)}</AlertDescription>
            </Alert>
          ) : null}
          <div className="flex justify-end gap-2">
            <Button type="button" variant="outline" onClick={cancel}>
              {t("common.cancel")}
            </Button>
            <Button type="button" disabled={save.isPending || sameOrder(shown, order)} onClick={() => save.mutate(shown)}>
              {save.isPending ? t("users.saving") : t("lifecycle.save")}
            </Button>
          </div>
        </div>
      ) : null}
    </section>
  );
}
