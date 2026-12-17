/**
 * Federation of a repository (task 3.5).
 *
 * - `FederationTab` (federated repositories): member cards with URL, key,
 *   *Current* badge, sync on/off (pause/resume), receiving-only and remove;
 *   **Add repository** (a connected deployment or a typed member URL), **Push
 *   configuration**, **Federation status** and **Convert to local**. Member
 *   changes are part of the draft and saved with Save; removing a saved member
 *   goes through `POST …/federation/removeMember` at once. On a member site
 *   (the federation is defined on another site) the members are read-only.
 * - `MultiSiteTab` (local repositories): Federation or Replication mode; in
 *   Federation mode the repository can be converted to a federated one.
 */
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Activity, ArrowRightLeft, Plus, Repeat, Share2, Trash2, Upload } from "lucide-react";
import { useId, useState } from "react";
import { useNavigate } from "react-router";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { StatusBadge } from "@indentia/ui/ops/kpi";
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
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardAction, CardContent, CardDescription, CardFooter, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldDescription, FieldError, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { RadioGroup, RadioGroupItem } from "@indentia/ui/primitives/radio-group";
import { artifactory, type FederationMember, type RepositoryConfig } from "../api";
import { useProjectScope, withScope } from "../app/scope";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { SwitchField, type Setter } from "./fields";
import {
  connectedDeployments,
  isCurrentMember,
  isMemberSite,
  memberKey,
  memberUrlFor,
  memberUrlProblem,
  savedMember,
  type MemberUrlProblem,
} from "./federationModel";
import { FederationStatusDialog } from "./FederationStatusDialog";
import { editUrl } from "./model";
import { useSiteBase } from "./useSiteBase";

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Invalidate the repository caches and open the editor of `key` as `rclass` (after a conversion). */
function useReopen() {
  const client = useQueryClient();
  const navigate = useNavigate();
  const [project] = useProjectScope();
  return async (key: string, rclass: "local" | "federated", tab: string) => {
    // Navigate first: the editor remounts (with the notice) once the new class has been read.
    navigate(withScope(editUrl({ key, rclass }, tab), project), { state: { converted: key } });
    await client.invalidateQueries({ queryKey: ["repositories"] });
  };
}

function Confirm({
  open,
  onOpenChange,
  title,
  description,
  action,
  onConfirm,
  destructive,
}: {
  open: boolean;
  onOpenChange: (o: boolean) => void;
  title: string;
  description: string;
  action: string;
  onConfirm: () => void;
  destructive?: boolean;
}) {
  const { t } = useI18n();
  return (
    <AlertDialog open={open} onOpenChange={onOpenChange}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{title}</AlertDialogTitle>
          <AlertDialogDescription>{description}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction variant={destructive ? "destructive" : "default"} onClick={onConfirm}>
            {action}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

// --- Federated: Federation tab ---

export function FederationTab({
  config,
  draft,
  set,
  dirty,
}: {
  /** The saved configuration. */
  config: RepositoryConfig;
  draft: RepositoryConfig;
  set: Setter;
  dirty: boolean;
}) {
  const { t } = useI18n();
  const base = useSiteBase();
  const client = useQueryClient();
  const reopen = useReopen();
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<string>();
  const [showStatus, setShowStatus] = useState(false);
  const [converting, setConverting] = useState(false);
  const [status, setStatus] = useState("");
  const members = draft.members ?? [];
  const readOnly = isMemberSite(config, base);
  const setMembers = (next: FederationMember[]) => set({ members: next });
  const patch = (url: string, p: Partial<FederationMember>) => setMembers(members.map((m) => (m.url === url ? { ...m, ...p } : m)));

  const push = useMutation({
    mutationFn: () => artifactory.federationConfigSync(config.key),
    onSuccess: () => setStatus(t("fed.push.done", { key: config.key })),
  });
  const remove = useMutation({
    mutationFn: (url: string) => artifactory.federationRemoveMember(config.key, url),
    onSuccess: async (_r, url) => {
      // The draft drops it too, so it still matches the server copy that is read again.
      setMembers(members.filter((m) => m.url !== url));
      setStatus(t("fed.member.removed", { url }));
      await client.invalidateQueries({ queryKey: ["repositories"] });
    },
  });
  const toLocal = useMutation({
    mutationFn: () => artifactory.federationConvertToLocal(config.key),
    onSuccess: () => reopen(config.key, "local", "multi-site"),
  });
  const failure = [push, remove, toLocal].find((m) => m.isError);

  const cards = members.map((m) => (
    <MemberCard
      key={m.url}
      member={m}
      current={isCurrentMember(m.url, base)}
      saved={savedMember(config.members, m.url)}
      readOnly={readOnly}
      onChange={(p) => patch(m.url, p)}
      // A saved member leaves through removeMember: offered only on a server that routes it.
      onRemove={
        !savedMember(config.members, m.url)
          ? () => setMembers(members.filter((x) => x.url !== m.url))
          : served("POST /artifactory/api/federation/removeMember")
            ? () => setRemoving(m.url)
            : undefined
      }
    />
  ));

  return (
    <div className="flex flex-col gap-4">
      {readOnly ? (
        <Alert>
          <AlertTitle>{t("fed.memberSite.title")}</AlertTitle>
          <AlertDescription>{t("fed.memberSite.description", { owner: String(config.federationOwner) })}</AlertDescription>
        </Alert>
      ) : null}
      <FormSectionCard
        icon={Share2}
        title={t("fed.members")}
        description={readOnly ? undefined : t("fed.members.hint")}
        learnMore={
          <div className="flex flex-wrap gap-2">
            <Button type="button" variant="outline" size="sm" onClick={() => setShowStatus(true)}>
              <Activity aria-hidden="true" />
              {t("fed.status.open")}
            </Button>
            {readOnly ? null : (
              <>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={dirty || push.isPending}
                  aria-describedby={dirty ? "fed-push-hint" : undefined}
                  onClick={() => push.mutate()}
                >
                  <Upload aria-hidden="true" />
                  {t("repos.action.push")}
                </Button>
                <Button type="button" size="sm" onClick={() => setAdding(true)}>
                  <Plus aria-hidden="true" />
                  {t("fed.add")}
                </Button>
              </>
            )}
          </div>
        }
      >
        <div className="flex flex-col gap-3">
          {dirty && !readOnly ? (
            <p id="fed-push-hint" className="text-xs text-muted-foreground">
              {t("fed.push.saveFirst")}
            </p>
          ) : null}
          <p role="status" className="text-sm text-muted-foreground empty:hidden">
            {push.isPending ? t("fed.push.pending") : remove.isPending ? t("fed.member.removing") : status}
          </p>
          {failure ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(failure.error)}</AlertDescription>
            </Alert>
          ) : null}
          {members.length === 0 ? (
            <Empty className="border">
              <EmptyHeader>
                <EmptyTitle>{t("fed.members.empty")}</EmptyTitle>
                <EmptyDescription>{t(readOnly ? "fed.members.empty.readOnly" : "fed.members.empty.hint")}</EmptyDescription>
              </EmptyHeader>
            </Empty>
          ) : (
            <ul aria-label={t("fed.members")} className="grid gap-3 lg:grid-cols-2">
              {cards}
            </ul>
          )}
        </div>
      </FormSectionCard>
      {readOnly ? null : (
        <FormSectionCard icon={ArrowRightLeft} title={t("fed.toLocal.section")} description={t("fed.toLocal.hint")}>
          <div>
            <Button type="button" variant="outline" disabled={dirty || toLocal.isPending} onClick={() => setConverting(true)}>
              {t("fed.toLocal")}
            </Button>
          </div>
        </FormSectionCard>
      )}
      {adding ? (
        <AddMemberDialog
          repoKey={config.key}
          members={members}
          deployments={connectedDeployments([config, draft], base)}
          onAdd={(m) => {
            setMembers([...members, m]);
            setStatus(t("fed.member.added", { url: m.url }));
          }}
          onClose={() => setAdding(false)}
        />
      ) : null}
      {showStatus ? <FederationStatusDialog repoKey={config.key} onClose={() => setShowStatus(false)} /> : null}
      <Confirm
        open={removing !== undefined}
        onOpenChange={(o) => !o && setRemoving(undefined)}
        title={t("fed.member.remove.title")}
        description={t("fed.member.remove.description", { url: removing ?? "", key: config.key })}
        action={t("fed.member.remove")}
        destructive
        onConfirm={() => removing && remove.mutate(removing)}
      />
      <Confirm
        open={converting}
        onOpenChange={setConverting}
        title={t("fed.toLocal.title", { key: config.key })}
        description={t("fed.toLocal.description")}
        action={t("fed.toLocal")}
        onConfirm={() => toLocal.mutate()}
      />
    </div>
  );
}

function MemberCard({
  member,
  current,
  saved,
  readOnly,
  onChange,
  onRemove,
}: {
  member: FederationMember;
  current: boolean;
  saved: boolean;
  readOnly: boolean;
  onChange: (p: Partial<FederationMember>) => void;
  /** Absent: the member cannot be removed here. */
  onRemove?: () => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const syncing = member.enabled !== false;
  return (
    <li>
      <Card role="group" aria-labelledby={`${id}-title ${id}-url`} className="h-full gap-3 py-4">
        <CardHeader className="px-4">
          <CardTitle id={`${id}-title`} className="font-mono text-sm">
            {memberKey(member.url) || member.url}
          </CardTitle>
          <CardDescription id={`${id}-url`} className="font-mono text-xs break-all">
            {member.url}
          </CardDescription>
          <CardAction className="flex flex-wrap justify-end gap-1">
            {current ? <Badge variant="secondary">{t("fed.member.current")}</Badge> : null}
            {saved ? null : <Badge variant="outline">{t("fed.member.new")}</Badge>}
            <StatusBadge variant={syncing ? "success" : "neutral"}>{t(syncing ? "fed.member.syncing" : "fed.member.paused")}</StatusBadge>
          </CardAction>
        </CardHeader>
        {readOnly || current ? null : (
          <>
            <CardContent className="flex flex-col gap-2 px-4">
              <SwitchField
                id={`${id}-sync`}
                label={t("fed.member.sync")}
                hint={t("fed.member.sync.hint")}
                checked={syncing}
                onChange={(v) => onChange({ enabled: v })}
              />
              <div className="flex items-start gap-2">
                <Checkbox
                  id={`${id}-recv`}
                  checked={Boolean(member.receivingOnly)}
                  aria-describedby={`${id}-recv-hint`}
                  onCheckedChange={(v) => onChange({ receivingOnly: v === true })}
                />
                <div className="flex flex-col gap-0.5">
                  <label htmlFor={`${id}-recv`} className="text-sm font-medium">
                    {t("fed.member.receivingOnly")}
                  </label>
                  <span id={`${id}-recv-hint`} className="text-xs text-muted-foreground">
                    {t("fed.member.receivingOnly.hint")}
                  </span>
                </div>
              </div>
            </CardContent>
            {onRemove ? (
              <CardFooter className="justify-end px-4">
                <Button type="button" variant="ghost" size="sm" onClick={onRemove} aria-label={t("fed.member.removeOne", { url: member.url })}>
                  <Trash2 aria-hidden="true" />
                  {t("fed.member.remove")}
                </Button>
              </CardFooter>
            ) : null}
          </>
        )}
        {current && !readOnly ? <CardContent className="px-4 text-xs text-muted-foreground">{t("fed.member.current.hint")}</CardContent> : null}
        {readOnly && member.receivingOnly ? (
          <CardContent className="px-4">
            <Badge variant="outline">{t("fed.member.receivingOnly")}</Badge>
          </CardContent>
        ) : null}
      </Card>
    </li>
  );
}

type AddMode = "deployment" | "url";

const URL_PROBLEMS: Record<MemberUrlProblem, MessageKey> = {
  required: "fed.add.url.required",
  url: "fed.add.url.invalid",
  path: "fed.add.url.path",
  duplicate: "fed.add.url.duplicate",
};

/** Add a member: one of the connected deployments (with a repository key) or a typed member URL. */
function AddMemberDialog({
  repoKey,
  members,
  deployments,
  onAdd,
  onClose,
}: {
  repoKey: string;
  members: FederationMember[];
  deployments: string[];
  onAdd: (m: FederationMember) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const id = useId();
  const [mode, setMode] = useState<AddMode>(deployments.length ? "deployment" : "url");
  const [deployment, setDeployment] = useState(deployments[0] ?? "");
  const [key, setKey] = useState(repoKey);
  const [url, setUrl] = useState("");
  const [touched, setTouched] = useState(false);
  const target = mode === "deployment" ? (deployment && key.trim() ? memberUrlFor(deployment, key) : "") : url.trim();
  const problem = memberUrlProblem(target, members);
  const showProblem = problem && (touched || problem === "duplicate");

  const submit = () => {
    setTouched(true);
    if (problem) return;
    onAdd({ url: target, enabled: true, receivingOnly: false });
    onClose();
  };

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-lg">
        <form
          noValidate
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            e.stopPropagation();
            submit();
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("fed.add.title")}</DialogTitle>
            <DialogDescription>{t("fed.add.description", { key: repoKey })}</DialogDescription>
          </DialogHeader>
          <RadioGroup value={mode} onValueChange={(v) => setMode(v as AddMode)} aria-label={t("fed.add.mode")} className="gap-2">
            <div className="flex items-center gap-2">
              <RadioGroupItem id={`${id}-dep`} value="deployment" disabled={deployments.length === 0} />
              <label htmlFor={`${id}-dep`} className="text-sm">
                {t("fed.add.mode.deployment")}
              </label>
            </div>
            <div className="flex items-center gap-2">
              <RadioGroupItem id={`${id}-url`} value="url" />
              <label htmlFor={`${id}-url`} className="text-sm">
                {t("fed.add.mode.url")}
              </label>
            </div>
          </RadioGroup>
          {deployments.length === 0 ? <p className="text-xs text-muted-foreground">{t("fed.add.noDeployments")}</p> : null}
          {mode === "deployment" ? (
            <div className="grid gap-4 sm:grid-cols-2">
              <Field>
                <FieldLabel htmlFor={`${id}-deployment`}>{t("fed.add.deployment")}</FieldLabel>
                <NativeSelect id={`${id}-deployment`} value={deployment} onChange={(e) => setDeployment(e.target.value)}>
                  {deployments.map((d) => (
                    <NativeSelectOption key={d} value={d}>
                      {d}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              </Field>
              <Field data-invalid={Boolean(showProblem)}>
                <FieldLabel htmlFor={`${id}-key`}>{t("fed.add.key")}</FieldLabel>
                <Input id={`${id}-key`} value={key} autoComplete="off" spellCheck={false} onChange={(e) => setKey(e.target.value)} />
              </Field>
              <p className="text-xs text-muted-foreground sm:col-span-2">
                {t("fed.add.preview")} <span className="font-mono break-all">{target || "—"}</span>
              </p>
            </div>
          ) : (
            <Field data-invalid={Boolean(showProblem)}>
              <FieldLabel htmlFor={`${id}-member`}>{t("fed.add.url")}</FieldLabel>
              <Input
                id={`${id}-member`}
                type="url"
                value={url}
                autoComplete="off"
                spellCheck={false}
                placeholder="https://site.example/artifactory/repo-key"
                aria-invalid={showProblem ? true : undefined}
                aria-describedby={showProblem ? `${id}-err` : `${id}-hint`}
                onChange={(e) => setUrl(e.target.value)}
              />
              {showProblem ? null : <FieldDescription id={`${id}-hint`}>{t("fed.add.url.hint")}</FieldDescription>}
            </Field>
          )}
          {showProblem && problem ? <FieldError id={`${id}-err`}>{t(URL_PROBLEMS[problem])}</FieldError> : null}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit">{t("fed.add.submit")}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

// --- Local: Multi-site tab ---

type MultiSiteMode = "federation" | "replication";

export function MultiSiteTab({ config, dirty, onReplications }: { config: RepositoryConfig; dirty: boolean; onReplications: () => void }) {
  const { t } = useI18n();
  const id = useId();
  const reopen = useReopen();
  const [mode, setMode] = useState<MultiSiteMode>((config.replications ?? []).length > 0 ? "replication" : "federation");
  const [confirm, setConfirm] = useState(false);
  const migrate = useMutation({
    mutationFn: () => artifactory.federationMigrate(config.key),
    onSuccess: () => reopen(config.key, "federated", "federation"),
  });
  return (
    <div className="flex flex-col gap-4">
      <FormSectionCard icon={Share2} title={t("multiSite.mode")} description={t("multiSite.mode.hint")}>
        <RadioGroup value={mode} onValueChange={(v) => setMode(v as MultiSiteMode)} aria-label={t("multiSite.mode")} className="gap-3">
          {(["federation", "replication"] as const).map((m) => (
            <div key={m} className="flex items-start gap-2">
              <RadioGroupItem id={`${id}-${m}`} value={m} aria-describedby={`${id}-${m}-hint`} className="mt-0.5" />
              <div className="flex flex-col gap-0.5">
                <label htmlFor={`${id}-${m}`} className="text-sm font-medium">
                  {t(`multiSite.${m}` as MessageKey)}
                </label>
                <span id={`${id}-${m}-hint`} className="text-xs text-muted-foreground">
                  {t(`multiSite.${m}.hint` as MessageKey)}
                </span>
              </div>
            </div>
          ))}
        </RadioGroup>
      </FormSectionCard>
      {mode === "federation" ? (
        <FormSectionCard icon={ArrowRightLeft} title={t("multiSite.convert.section")} description={t("multiSite.convert.hint")}>
          <div className="flex flex-col gap-3">
            {dirty ? <p className="text-xs text-muted-foreground">{t("multiSite.convert.saveFirst")}</p> : null}
            <p role="status" className="text-sm text-muted-foreground empty:hidden">
              {migrate.isPending ? t("multiSite.convert.pending") : ""}
            </p>
            {migrate.isError ? (
              <Alert variant="destructive" role="alert">
                <AlertDescription>{message(migrate.error)}</AlertDescription>
              </Alert>
            ) : null}
            <div>
              <Button type="button" disabled={dirty || migrate.isPending} onClick={() => setConfirm(true)}>
                {t("multiSite.convert")}
              </Button>
            </div>
          </div>
        </FormSectionCard>
      ) : (
        <FormSectionCard icon={Repeat} title={t("multiSite.replication")}>
          <div className="flex flex-col items-start gap-3">
            <p className="text-sm text-muted-foreground">
              {t("multiSite.replication.count", { count: (config.replications ?? []).length })}
            </p>
            <Button type="button" variant="outline" onClick={onReplications}>
              {t("multiSite.replication.open")}
            </Button>
          </div>
        </FormSectionCard>
      )}
      <Confirm
        open={confirm}
        onOpenChange={setConfirm}
        title={t("multiSite.convert.title", { key: config.key })}
        description={t("multiSite.convert.description")}
        action={t("multiSite.convert")}
        onConfirm={() => migrate.mutate()}
      />
    </div>
  );
}
