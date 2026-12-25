import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Bot, Plus } from "lucide-react";
import { useState, type FormEvent } from "react";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Field, FieldDescription, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { ApiError, queries } from "../api";
import { harbor, type HarborRobot, type IssuedRobot, type RobotRequest } from "../api/harbor";
import { CopyButton } from "../components/CopyButton";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";

const key = ["harbor", "robots"] as const;

type View = { mode: "list" } | { mode: "new" } | { mode: "issued"; result: IssuedRobot } | { mode: "revoke"; robot: HarborRobot };

export function HarborRobotsDialog({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [page, setPage] = useState(1);
  const [view, setView] = useState<View>({ mode: "list" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>();
  const [revoked, setRevoked] = useState("");
  const list = useQuery({
    queryKey: [...key, page],
    queryFn: ({ signal }) => harbor.robots(page, signal),
    enabled: view.mode === "list",
  });

  function show(next: View) {
    setError(undefined);
    setRevoked("");
    setView(next);
  }
  function refresh() {
    void client.invalidateQueries({ queryKey: key });
    void client.invalidateQueries({ queryKey: queries.keys.tokens });
  }
  // The token lives only in the open dialog. Returning the response through
  // a query or mutation would leave it in the cache after dismissal.
  async function create(draft: RobotRequest) {
    setBusy(true);
    setError(undefined);
    try {
      const result = await harbor.create(draft);
      show({ mode: "issued", result });
      setPage(1);
      refresh();
    } catch (e) {
      setError(e instanceof ApiError && e.status === 409 ? new Error(t("robots.exists")) : e);
    } finally {
      setBusy(false);
    }
  }
  async function revoke(robot: HarborRobot) {
    setBusy(true);
    setError(undefined);
    try {
      await harbor.revoke(robot.id);
      if (page > 1 && list.data?.items.length === 1) setPage(page - 1);
      show({ mode: "list" });
      setRevoked(robot.name);
      refresh();
    } catch (e) {
      setError(e);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>
            {view.mode === "revoke" ? t("robots.confirm", { name: view.robot.name }) : view.mode === "issued"
              ? t("robots.issued") : view.mode === "new" ? t("robots.new") : t("robots.title")}
          </DialogTitle>
          <DialogDescription>
            {view.mode === "revoke" ? t("robots.warning") : view.mode === "issued" ? t("robots.once") : t("robots.intro")}
          </DialogDescription>
        </DialogHeader>
        {error ? <ErrorState error={error} /> : null}
        {view.mode === "new" ? (
          <NewRobot busy={busy} onCancel={() => show({ mode: "list" })} onCreate={create} />
        ) : view.mode === "issued" ? (
          <Issued result={view.result} onDone={() => show({ mode: "list" })} />
        ) : view.mode === "revoke" ? (
          <>
            <Permissions robot={view.robot} />
            <DialogFooter>
              <Button variant="outline" disabled={busy} onClick={() => show({ mode: "list" })}>{t("common.cancel")}</Button>
              <Button variant="destructive" disabled={busy} onClick={() => void revoke(view.robot)}>{t("tokens.revoke")}</Button>
            </DialogFooter>
          </>
        ) : (
          <>
            {revoked ? <p role="status" className="text-sm">{t("robots.revoked", { name: revoked })}</p> : null}
            {list.isPending ? <Loading /> : list.isError ? <ErrorState error={list.error} onRetry={() => void list.refetch()} /> : (
              <>
                {!list.data.items.length ? <p className="rounded-md border p-5 text-center text-sm text-muted-foreground">{t("robots.empty")}</p> : (
                  <ul className="divide-y rounded-md border">
                    {list.data.items.map((robot) => (
                      <li key={robot.id} className="flex flex-wrap items-center justify-between gap-3 p-3">
                        <div className="min-w-0 space-y-1">
                          <div className="flex items-center gap-2 text-sm font-medium">
                            <Bot className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
                            <span className="break-all">{robot.name}</span>
                            {robot.disable ? <Badge variant="outline">{t("robots.disabled")}</Badge> : null}
                          </div>
                          <Permissions robot={robot} />
                        </div>
                        <Button variant="outline" size="sm" aria-label={t("robots.revoke", { name: robot.name })}
                          onClick={() => show({ mode: "revoke", robot })}>{t("tokens.revoke")}</Button>
                      </li>
                    ))}
                  </ul>
                )}
                {page > 1 || list.data.hasNext ? (
                  <div className="flex items-center justify-between gap-2 text-sm">
                    <Button size="sm" variant="outline" disabled={page === 1} onClick={() => setPage(page - 1)}>{t("robots.prev")}</Button>
                    <span>{t("robots.page", { page })}</span>
                    <Button size="sm" variant="outline" disabled={!list.data.hasNext} onClick={() => setPage(page + 1)}>{t("robots.next")}</Button>
                  </div>
                ) : null}
                <DialogFooter>
                  <Button onClick={() => show({ mode: "new" })}><Plus aria-hidden="true" />{t("robots.new")}</Button>
                </DialogFooter>
              </>
            )}
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}

function Permissions({ robot }: { robot: HarborRobot }) {
  const { t } = useI18n();
  return (
    <div className="text-sm text-muted-foreground">
      {robot.permissions.length ? robot.permissions.map(({ namespace, access }, index) => (
        <p key={index} className="break-all">
          {namespace} · {access.some((a) => a.action === "push") ? t("robots.write") : access.some((a) => a.action === "pull")
            ? t("robots.read") : t("robots.noAccess")}
        </p>
      )) : t("robots.noAccess")}
    </div>
  );
}

function NewRobot({ busy, onCancel, onCreate }: { busy: boolean; onCancel: () => void; onCreate: (draft: RobotRequest) => Promise<void> }) {
  const { t } = useI18n();
  const projects = useQuery({ queryKey: ["harbor", "projects"], queryFn: ({ signal }) => harbor.projects(signal) });
  const [name, setName] = useState("");
  const [project, setProject] = useState("");
  const [push, setPush] = useState(false);
  const [days, setDays] = useState("30");
  const valid = /^[a-zA-Z0-9-]{1,53}$/.test(name) && projects.data?.includes(project)
    && Number.isInteger(Number(days)) && Number(days) >= 1 && Number(days) <= 36500;
  function submit(e: FormEvent) {
    e.preventDefault();
    if (valid && !busy) void onCreate({ name, project, push, days: Number(days) });
  }
  return (
    <form className="space-y-4" onSubmit={submit}>
      {projects.isPending ? <Loading /> : projects.isError ? <ErrorState error={projects.error} onRetry={() => void projects.refetch()} />
        : !projects.data.length ? <p className="text-sm">{t("robots.none")}</p> : (
          <fieldset disabled={busy} className="grid gap-4">
            <Field>
              <FieldLabel htmlFor="robot-name">{t("robots.name")}</FieldLabel>
              <Input id="robot-name" required maxLength={53} autoComplete="off" value={name} onChange={(e) => setName(e.target.value)}
                aria-invalid={!!name && !/^[a-zA-Z0-9-]+$/.test(name)} aria-describedby="robot-hint" />
              <FieldDescription id="robot-hint">{t("robots.hint")}</FieldDescription>
            </Field>
            <Field>
              <FieldLabel htmlFor="robot-project">{t("robots.project")}</FieldLabel>
              <NativeSelect id="robot-project" required value={project} onChange={(e) => setProject(e.target.value)}>
                <NativeSelectOption value="">{t("robots.choose")}</NativeSelectOption>
                {projects.data.map((p) => <NativeSelectOption key={p} value={p}>{p}</NativeSelectOption>)}
              </NativeSelect>
            </Field>
            <div className="grid gap-4 sm:grid-cols-2">
              <Field>
                <FieldLabel htmlFor="robot-access">{t("robots.access")}</FieldLabel>
                <NativeSelect id="robot-access" value={push ? "push" : "pull"} onChange={(e) => setPush(e.target.value === "push")}>
                  <NativeSelectOption value="pull">{t("robots.read")}</NativeSelectOption>
                  <NativeSelectOption value="push">{t("robots.write")}</NativeSelectOption>
                </NativeSelect>
              </Field>
              <Field>
                <FieldLabel htmlFor="robot-days">{t("robots.days")}</FieldLabel>
                <Input type="number" id="robot-days" min={1} max={36500} required value={days} onChange={(e) => setDays(e.target.value)} />
              </Field>
            </div>
          </fieldset>
        )}
      <DialogFooter>
        <Button type="button" variant="outline" disabled={busy} onClick={onCancel}>{t("common.cancel")}</Button>
        <Button type="submit" disabled={!valid || busy}>{busy ? t("common.loading") : t("robots.create")}</Button>
      </DialogFooter>
    </form>
  );
}

function Issued({ result, onDone }: { result: IssuedRobot; onDone: () => void }) {
  const { t, locale } = useI18n();
  return (
    <>
      {([
        ["user", t("tokens.field.username"), result.name, t("robots.copyName")],
        ["token", t("tokens.generate.value"), result.secret, t("robots.copy")],
      ] as const).map(([field, label, value, copy]) => (
        <Field key={field}>
          <FieldLabel htmlFor={field}>{label}</FieldLabel>
          <div className="flex items-center gap-1">
            <Input id={field} value={value} readOnly autoComplete="off" spellCheck={false} className="font-mono text-xs" onFocus={(e) => e.target.select()} />
            <CopyButton text={value} label={copy} />
          </div>
        </Field>
      ))}
      <p className="text-sm text-muted-foreground">
        {t("tokens.col.expiry")} · {result.expires_at === -1 ? t("tokens.never") : new Date(result.expires_at * 1000).toLocaleString(locale)}
      </p>
      <DialogFooter><Button onClick={onDone}>{t("tokens.generate.done")}</Button></DialogFooter>
    </>
  );
}
