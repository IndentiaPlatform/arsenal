import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, GitPullRequest, Heart, MessageSquare, Plus, Send, ShieldCheck, X } from "lucide-react";
import { useState, type FormEvent } from "react";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Textarea } from "@indentia/ui/primitives/textarea";
import { hub, type Discussion, type HubRepo } from "../api/hub";
import { useI18n } from "../i18n/i18n";
import { ErrorState, Loading } from "../components/State";
import { fmtDate, GatedBadge, VisibilityBadge } from "./shared";

export function LikeControl({ kind, ns, name }: { kind: "model" | "dataset"; ns: string; name: string }) {
  const client = useQueryClient();
  const [liked, setLiked] = useState(false);
  const likers = useQuery({
    queryKey: ["hub-likers", kind, ns, name],
    queryFn: () => (kind === "model" ? hub.models.likers(ns, name) : hub.datasets.likers(ns, name)),
    retry: false,
  });
  const toggle = useMutation({
    mutationFn: () =>
      kind === "model"
        ? liked
          ? hub.models.unlike(ns, name)
          : hub.models.like(ns, name)
        : liked
          ? hub.datasets.unlike(ns, name)
          : hub.datasets.like(ns, name),
    onSuccess: (res) => {
      setLiked(res.liked);
      void client.invalidateQueries({ queryKey: ["hub-likers", kind, ns, name] });
    },
  });
  return (
    <Button
      variant={liked ? "default" : "outline"}
      size="sm"
      onClick={() => toggle.mutate()}
      disabled={toggle.isPending}
      title={likers.data?.likers?.join(", ") || undefined}
    >
      <Heart size={15} className={liked ? "fill-current" : ""} /> {likers.data?.count ?? 0}
    </Button>
  );
}

export function AccessPanel({ kind, ns, name, gated }: { kind: "model" | "dataset"; ns: string; name: string; gated: unknown }) {
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const [message, setMessage] = useState<{ ok?: string; error?: string }>({});
  const requests = useQuery({
    queryKey: ["hub-access", kind, ns, name],
    queryFn: () => hub.access.list(kind, ns, name),
    enabled: !!gated,
    retry: false,
  });
  const request = useMutation({
    mutationFn: () => hub.access.request(kind, ns, name, { message: nl ? "Toegang aangevraagd via de UI" : "Access requested from the UI" }),
    onSuccess: (r) => {
      setMessage({ ok: r.state === "approved" ? (nl ? "Toegang direct goedgekeurd." : "Access auto-approved.") : nl ? "Aanvraag verstuurd." : "Request submitted." });
      void client.invalidateQueries({ queryKey: ["hub-access", kind, ns, name] });
    },
    onError: (e: Error) => setMessage({ error: e.message }),
  });
  const decide = useMutation({
    mutationFn: ({ id, state }: { id: string; state: "approved" | "rejected" }) => hub.access.decide(kind, ns, name, id, state),
    onSuccess: () => void client.invalidateQueries({ queryKey: ["hub-access", kind, ns, name] }),
  });
  if (!gated) return null;
  return (
    <Card>
      <CardHeader className="flex flex-row items-center justify-between gap-2">
        <CardTitle className="text-base flex items-center gap-2">
          <ShieldCheck size={17} /> {nl ? "Toegang" : "Access"}
          <GatedBadge gated={gated} />
        </CardTitle>
        <Button size="sm" variant="outline" onClick={() => request.mutate()} disabled={request.isPending}>
          {nl ? "Toegang aanvragen" : "Request access"}
        </Button>
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        {message.ok ? (
          <Alert>
            <AlertDescription>{message.ok}</AlertDescription>
          </Alert>
        ) : null}
        {message.error ? (
          <Alert variant="destructive">
            <AlertDescription>{message.error}</AlertDescription>
          </Alert>
        ) : null}
        {requests.data?.items?.length ? (
          <div className="flex flex-col gap-2">
            {requests.data.items.map((r) => (
              <div key={r.id} className="flex flex-wrap items-center justify-between gap-2 rounded-md border p-2 text-sm">
                <div>
                  <strong>{r.user}</strong>{" "}
                  <span className="text-muted-foreground">
                    {fmtDate(r.created)} ·{" "}
                    {typeof r.fields === "object" && r.fields && "message" in r.fields
                      ? String((r.fields as { message?: unknown }).message ?? "")
                      : ""}
                  </span>
                </div>
                <div className="flex items-center gap-2">
                  <Badge variant={r.state === "approved" ? "success" : r.state === "rejected" ? "destructive" : "warning"}>{r.state}</Badge>
                  {r.state === "pending" ? (
                    <>
                      <Button size="xs" variant="outline" onClick={() => decide.mutate({ id: r.id, state: "approved" })}>
                        <Check size={13} /> {nl ? "Goedkeuren" : "Approve"}
                      </Button>
                      <Button size="xs" variant="ghost" onClick={() => decide.mutate({ id: r.id, state: "rejected" })}>
                        <X size={13} /> {nl ? "Afwijzen" : "Reject"}
                      </Button>
                    </>
                  ) : null}
                </div>
              </div>
            ))}
          </div>
        ) : (
          <p className="text-sm text-muted-foreground">
            {nl
              ? "Alleen eigenaars en beheerders zien hier de binnengekomen aanvragen."
              : "Owners and administrators see incoming access requests here."}
          </p>
        )}
      </CardContent>
    </Card>
  );
}

export function RepoEditDialog({
  kind,
  repo,
  open,
  onOpenChange,
}: {
  kind: "model" | "dataset";
  repo: HubRepo;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const [description, setDescription] = useState(repo.description ?? "");
  const [visibility, setVisibility] = useState(repo.visibility);
  const [license, setLicense] = useState(repo.license ?? "");
  const [task, setTask] = useState(repo.task ?? "");
  const [library, setLibrary] = useState(repo.library ?? "");
  const [tags, setTags] = useState((repo.tags ?? []).join(", "));
  const [gated, setGated] = useState(repo.gated?.mode ?? "none");
  const save = useMutation({
    mutationFn: () =>
      hub.repos.patch(kind, repo.namespace, repo.name, {
        description,
        visibility,
        license: license.trim() || null,
        task: task.trim() || null,
        library: library.trim() || null,
        tags: tags
          .split(",")
          .map((t) => t.trim())
          .filter(Boolean),
        gated: gated === "none" ? null : { mode: gated },
      }),
    onSuccess: () => {
      void client.invalidateQueries({ queryKey: ["hub-repo", kind, repo.namespace, repo.name] });
      void client.invalidateQueries({ queryKey: ["hub-repos"] });
      onOpenChange(false);
    },
  });
  function submit(e: FormEvent) {
    e.preventDefault();
    save.mutate();
  }
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-xl">
        <DialogHeader>
          <DialogTitle>{nl ? "Repository-instellingen" : "Repository settings"}</DialogTitle>
          <DialogDescription>
            <span className="font-mono">{repo.path}</span>
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={submit} className="grid gap-4">
          <div className="grid gap-4 sm:grid-cols-2">
            <Field>
              <FieldLabel htmlFor="edit-vis">{nl ? "Zichtbaarheid" : "Visibility"}</FieldLabel>
              <NativeSelect id="edit-vis" value={visibility} onChange={(e) => setVisibility(e.target.value as HubRepo["visibility"])}>
                <NativeSelectOption value="public">Public</NativeSelectOption>
                <NativeSelectOption value="internal">Internal</NativeSelectOption>
                <NativeSelectOption value="private">Private</NativeSelectOption>
              </NativeSelect>
            </Field>
            <Field>
              <FieldLabel htmlFor="edit-gated">{nl ? "Toegang" : "Gated access"}</FieldLabel>
              <NativeSelect id="edit-gated" value={gated} onChange={(e) => setGated(e.target.value)}>
                <NativeSelectOption value="none">Open</NativeSelectOption>
                <NativeSelectOption value="manual">Manual</NativeSelectOption>
                <NativeSelectOption value="automatic">Automatic</NativeSelectOption>
              </NativeSelect>
            </Field>
            <Field>
              <FieldLabel htmlFor="edit-license">License</FieldLabel>
              <Input id="edit-license" value={license} onChange={(e) => setLicense(e.target.value)} />
            </Field>
            {kind === "model" ? (
              <>
                <Field>
                  <FieldLabel htmlFor="edit-task">Pipeline tag</FieldLabel>
                  <Input id="edit-task" value={task} onChange={(e) => setTask(e.target.value)} />
                </Field>
                <Field>
                  <FieldLabel htmlFor="edit-library">Library</FieldLabel>
                  <Input id="edit-library" value={library} onChange={(e) => setLibrary(e.target.value)} />
                </Field>
              </>
            ) : null}
          </div>
          <Field>
            <FieldLabel htmlFor="edit-desc">{nl ? "Omschrijving" : "Description"}</FieldLabel>
            <Textarea id="edit-desc" rows={3} value={description} onChange={(e) => setDescription(e.target.value)} />
          </Field>
          <Field>
            <FieldLabel htmlFor="edit-tags">Tags</FieldLabel>
            <Input id="edit-tags" value={tags} onChange={(e) => setTags(e.target.value)} />
          </Field>
          {save.error ? (
            <Alert variant="destructive">
              <AlertDescription>{save.error.message}</AlertDescription>
            </Alert>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
              {nl ? "Annuleren" : "Cancel"}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {nl ? "Opslaan" : "Save"}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function DiscussionDetail({ kind, ns, name, num, onBack }: { kind: "model" | "dataset"; ns: string; name: string; num: number; onBack: () => void }) {
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const [comment, setComment] = useState("");
  const query = useQuery({
    queryKey: ["hub-discussion", kind, ns, name, num],
    queryFn: () => hub.discussions.get(kind, ns, name, num),
  });
  const refresh = () => void client.invalidateQueries({ queryKey: ["hub-discussion", kind, ns, name, num] });
  const addComment = useMutation({
    mutationFn: () => hub.discussions.comment(kind, ns, name, num, comment.trim()),
    onSuccess: () => {
      setComment("");
      refresh();
    },
  });
  const status = useMutation({
    mutationFn: (next: "open" | "closed") => hub.discussions.status(kind, ns, name, num, next),
    onSuccess: refresh,
  });
  const merge = useMutation({
    mutationFn: () => hub.discussions.merge(kind, ns, name, num),
    onSuccess: refresh,
  });
  if (query.isError) return <ErrorState error={query.error} onRetry={() => void query.refetch()} />;
  if (query.isPending) return <Loading />;
  const d: Discussion = query.data;
  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <Button variant="ghost" size="sm" onClick={onBack}>
            ← {nl ? "Alle discussies" : "All discussions"}
          </Button>
          <h3 className="text-lg font-semibold mt-1 flex items-center gap-2">
            {d.is_pull_request ? <GitPullRequest size={18} /> : <MessageSquare size={18} />} #{d.num} {d.title}
          </h3>
          <p className="text-xs text-muted-foreground">
            {d.author} · {fmtDate(d.created)}
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Badge variant={d.status === "open" ? "success" : "secondary"}>{d.status}</Badge>
          {d.merged ? <Badge variant="default">merged</Badge> : null}
          <Button size="sm" variant="outline" onClick={() => status.mutate(d.status === "open" ? "closed" : "open")}>
            {d.status === "open" ? (nl ? "Sluiten" : "Close") : nl ? "Heropenen" : "Reopen"}
          </Button>
          {d.is_pull_request && !d.merged ? (
            <Button size="sm" onClick={() => merge.mutate()} disabled={merge.isPending}>
              {nl ? "Mergen" : "Merge"}
            </Button>
          ) : null}
        </div>
      </div>
      <div className="flex flex-col gap-3">
        {[...(d.events ?? []), ...(d.comments ?? [])].map((c) => (
          <Card key={c.id} className={"hidden" in c && c.hidden ? "opacity-50" : ""}>
            <CardContent className="pt-4">
              <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground mb-1">
                <strong className="text-foreground">{c.author}</strong>
                <span>{fmtDate(c.created)}</span>
              </div>
              <p className="text-sm whitespace-pre-wrap break-words">{c.body}</p>
            </CardContent>
          </Card>
        ))}
      </div>
      <div className="flex flex-col gap-2">
        <Textarea
          rows={3}
          aria-label={nl ? "Reactie" : "Comment"}
          placeholder={nl ? "Schrijf een reactie…" : "Write a comment…"}
          value={comment}
          onChange={(e) => setComment(e.target.value)}
        />
        {addComment.error ? <Alert variant="destructive"><AlertDescription>{addComment.error.message}</AlertDescription></Alert> : null}
        <div>
          <Button size="sm" onClick={() => addComment.mutate()} disabled={!comment.trim() || addComment.isPending}>
            <Send size={14} /> {nl ? "Plaatsen" : "Post"}
          </Button>
        </div>
      </div>
    </div>
  );
}

export function DiscussionsTab({ kind, ns, name }: { kind: "model" | "dataset"; ns: string; name: string }) {
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const [open, setOpen] = useState<number | null>(null);
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [isPr, setIsPr] = useState(false);
  const list = useQuery({
    queryKey: ["hub-discussions", kind, ns, name],
    queryFn: () => hub.discussions.list(kind, ns, name),
  });
  const create = useMutation({
    mutationFn: () =>
      hub.discussions.create(kind, ns, name, {
        title: title.trim(),
        description: body,
        is_pull_request: isPr,
      }),
    onSuccess: (d) => {
      setTitle("");
      setBody("");
      setIsPr(false);
      setOpen(d.num);
      void client.invalidateQueries({ queryKey: ["hub-discussions", kind, ns, name] });
    },
  });
  if (open !== null) {
    return <DiscussionDetail kind={kind} ns={ns} name={name} num={open} onBack={() => setOpen(null)} />;
  }
  return (
    <div className="grid gap-5 lg:grid-cols-[1fr_360px]">
      <div className="flex flex-col gap-3">
        {list.isError ? (
          <ErrorState error={list.error} onRetry={() => void list.refetch()} />
        ) : list.isPending ? (
          <Loading />
        ) : list.data.discussions.length === 0 ? (
          <Card>
            <CardContent className="py-10 text-center text-sm text-muted-foreground">
              {nl ? "Nog geen discussies of pull requests." : "No discussions or pull requests yet."}
            </CardContent>
          </Card>
        ) : (
          list.data.discussions.map((d) => (
            <button key={d.num} type="button" onClick={() => setOpen(d.num)} className="text-left rounded-lg border bg-card p-4 hover:border-primary/50">
              <div className="flex items-center justify-between gap-2">
                <span className="font-medium flex items-center gap-2">
                  {d.is_pull_request ? <GitPullRequest size={16} /> : <MessageSquare size={16} />} #{d.num} {d.title}
                </span>
                <Badge variant={d.status === "open" ? "success" : "secondary"}>{d.status}</Badge>
              </div>
              <p className="text-xs text-muted-foreground mt-1">
                {d.author} · {fmtDate(d.created)} · {d.comments?.length ?? 0} {nl ? "reacties" : "comments"}
              </p>
            </button>
          ))
        )}
      </div>
      <Card className="h-fit">
        <CardHeader>
          <CardTitle className="text-base">{nl ? "Nieuwe discussie" : "New discussion"}</CardTitle>
        </CardHeader>
        <CardContent className="flex flex-col gap-3">
          <Field>
            <FieldLabel htmlFor="disc-title">{nl ? "Titel" : "Title"}</FieldLabel>
            <Input id="disc-title" value={title} onChange={(e) => setTitle(e.target.value)} />
          </Field>
          <Field>
            <FieldLabel htmlFor="disc-body">{nl ? "Bericht" : "Message"}</FieldLabel>
            <Textarea id="disc-body" rows={4} value={body} onChange={(e) => setBody(e.target.value)} />
          </Field>
          <label className="flex items-center gap-2 text-sm">
            <Checkbox checked={isPr} onCheckedChange={(v) => setIsPr(v === true)} /> {nl ? "Pull request" : "Pull request"}
          </label>
          {create.error ? <Alert variant="destructive"><AlertDescription>{create.error.message}</AlertDescription></Alert> : null}
          <Button size="sm" onClick={() => create.mutate()} disabled={!title.trim() || create.isPending}>
            <Plus size={14} /> {nl ? "Start discussie" : "Start discussion"}
          </Button>
        </CardContent>
      </Card>
    </div>
  );
}

export function RepoBadges({ repo }: { repo?: HubRepo }) {
  if (!repo) return null;
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      <VisibilityBadge visibility={repo.visibility} />
      <GatedBadge gated={repo.gated} />
      {repo.license ? <Badge variant="outline">{repo.license}</Badge> : null}
    </div>
  );
}
