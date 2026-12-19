import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, BookOpen, Boxes, Cpu, FolderPlus, Globe, Lock, Plus, RefreshCw, Settings2, Trash2 } from "lucide-react";
import { useState, type FormEvent } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent } from "@indentia/ui/primitives/card";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Switch } from "@indentia/ui/primitives/switch";
import { Textarea } from "@indentia/ui/primitives/textarea";
import { hub, type Collection } from "../api/hub";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { fmtDate } from "./shared";

function CollectionDialog({
  open,
  onOpenChange,
  existing,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  existing?: Collection;
}) {
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const navigate = useNavigate();
  const [title, setTitle] = useState(existing?.title ?? "");
  const [description, setDescription] = useState(existing?.description ?? "");
  const [isPrivate, setIsPrivate] = useState(existing?.private ?? false);
  const save = useMutation({
    mutationFn: () =>
      existing
        ? hub.collections.patch(existing.owner, existing.slug, { title, description, private: isPrivate })
        : hub.collections.create({ title, description, private: isPrivate }),
    onSuccess: (c) => {
      void client.invalidateQueries({ queryKey: ["hub-collections"] });
      void client.invalidateQueries({ queryKey: ["hub-collection", c.owner, c.slug] });
      onOpenChange(false);
      if (!existing) navigate(`/collections/${encodeURIComponent(c.owner)}/${encodeURIComponent(c.slug)}`);
    },
  });
  function submit(e: FormEvent) {
    e.preventDefault();
    if (!title.trim() || save.isPending) return;
    save.mutate();
  }
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{existing ? (nl ? "Collectie bewerken" : "Edit collection") : nl ? "Nieuwe collectie" : "New collection"}</DialogTitle>
          <DialogDescription>
            {nl ? "Groepeer modellen en datasets tot een curated lijst." : "Group models and datasets into a curated list."}
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={submit} className="flex flex-col gap-4">
          <Field>
            <FieldLabel htmlFor="col-title">{nl ? "Titel" : "Title"}</FieldLabel>
            <Input id="col-title" required value={title} onChange={(e) => setTitle(e.target.value)} placeholder={nl ? "Beste Nederlandse LLM's" : "Best Dutch LLMs"} />
          </Field>
          <Field>
            <FieldLabel htmlFor="col-desc">{nl ? "Omschrijving" : "Description"}</FieldLabel>
            <Textarea id="col-desc" rows={3} value={description} onChange={(e) => setDescription(e.target.value)} />
          </Field>
          <label className="flex items-center justify-between rounded-md border p-3 text-sm">
            <span className="flex items-center gap-2">
              {isPrivate ? <Lock size={15} /> : <Globe size={15} />} {nl ? "Privécollectie" : "Private collection"}
            </span>
            <Switch checked={isPrivate} onCheckedChange={setIsPrivate} />
          </label>
          {save.error ? <Alert variant="destructive"><AlertDescription>{save.error.message}</AlertDescription></Alert> : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
              {nl ? "Annuleren" : "Cancel"}
            </Button>
            <Button type="submit" disabled={!title.trim() || save.isPending}>
              {existing ? (nl ? "Opslaan" : "Save") : nl ? "Aanmaken" : "Create"}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function CollectionsPage() {
  const nl = useI18n().locale === "nl";
  const [open, setOpen] = useState(false);
  const query = useQuery({ queryKey: ["hub-collections"], queryFn: () => hub.collections.list() });
  return (
    <section className="flex flex-col gap-5">
      <PageHeading
        icon={<BookOpen />}
        title={nl ? "Collecties" : "Collections"}
        description={nl ? "Curated lijsten van modellen en datasets, gedeeld binnen je namespace." : "Curated lists of models and datasets shared in your namespace."}
        actions={
          <>
            <Button variant="outline" size="sm" onClick={() => void query.refetch()} disabled={query.isFetching}>
              <RefreshCw size={15} />
            </Button>
            <Button size="sm" onClick={() => setOpen(true)}>
              <Plus size={15} /> {nl ? "Nieuwe collectie" : "New collection"}
            </Button>
          </>
        }
      />
      {query.isError ? (
        <ErrorState error={query.error} onRetry={() => void query.refetch()} />
      ) : query.isPending ? (
        <Loading />
      ) : query.data.items.length === 0 ? (
        <Card>
          <CardContent className="flex flex-col items-center gap-3 py-14 text-center">
            <div className="flex h-12 w-12 items-center justify-center rounded-xl bg-muted">
              <BookOpen size={22} />
            </div>
            <p className="font-medium">{nl ? "Nog geen collecties" : "No collections yet"}</p>
            <p className="text-sm text-muted-foreground">
              {nl ? "Maak een collectie om modellen en datasets te groeperen." : "Create a collection to group models and datasets."}
            </p>
            <Button onClick={() => setOpen(true)}>
              <Plus size={15} /> {nl ? "Nieuwe collectie" : "New collection"}
            </Button>
          </CardContent>
        </Card>
      ) : (
        <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
          {query.data.items.map((c) => (
            <Link key={c.id} to={`/collections/${encodeURIComponent(c.owner)}/${encodeURIComponent(c.slug)}`} className="rounded-xl border bg-card p-4 hover:border-primary/50 hover:shadow-md transition">
              <div className="flex items-start justify-between gap-2">
                <h3 className="font-semibold flex items-center gap-2">
                  <FolderPlus size={17} /> {c.title}
                </h3>
                <Badge variant={c.private ? "outline" : "success"}>{c.private ? "Private" : "Public"}</Badge>
              </div>
              <p className="mt-1 text-sm text-muted-foreground line-clamp-2 min-h-10">{c.description || (nl ? "Geen omschrijving." : "No description.")}</p>
              <div className="mt-3 flex items-center justify-between text-xs text-muted-foreground">
                <span>{c.owner} · {c.items?.length ?? 0} {nl ? "items" : "items"}</span>
                <span>{fmtDate(c.updated)}</span>
              </div>
            </Link>
          ))}
        </div>
      )}
      <CollectionDialog open={open} onOpenChange={setOpen} />
    </section>
  );
}

export function CollectionDetailPage() {
  const { owner = "", slug = "" } = useParams();
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const navigate = useNavigate();
  const [editOpen, setEditOpen] = useState(false);
  const [addOpen, setAddOpen] = useState(false);
  const [itemType, setItemType] = useState("model");
  const [itemId, setItemId] = useState("");
  const [note, setNote] = useState("");
  const query = useQuery({
    queryKey: ["hub-collection", owner, slug],
    queryFn: () => hub.collections.get(owner, slug),
  });
  const add = useMutation({
    mutationFn: () => hub.collections.addItem(owner, slug, { item_id: itemId.trim(), item_type: itemType, note }),
    onSuccess: (c) => {
      client.setQueryData(["hub-collection", owner, slug], c);
      setAddOpen(false);
      setItemId("");
      setNote("");
    },
  });
  const removeItem = useMutation({
    mutationFn: (id: string) => hub.collections.removeItem(owner, slug, id),
    onSuccess: (c) => client.setQueryData(["hub-collection", owner, slug], c),
  });
  const remove = useMutation({
    mutationFn: () => hub.collections.remove(owner, slug),
    onSuccess: () => {
      void client.invalidateQueries({ queryKey: ["hub-collections"] });
      navigate("/collections");
    },
  });
  if (query.isError) {
    return (
      <section className="flex flex-col gap-4">
        <Button variant="ghost" size="sm" asChild>
          <Link to="/collections">
            <ArrowLeft size={15} /> {nl ? "Collecties" : "Collections"}
          </Link>
        </Button>
        <ErrorState error={query.error} onRetry={() => void query.refetch()} />
      </section>
    );
  }
  if (query.isPending) return <Loading />;
  const c = query.data;
  function submitItem(e: FormEvent) {
    e.preventDefault();
    if (!itemId.trim() || add.isPending) return;
    add.mutate();
  }
  return (
    <section className="flex flex-col gap-5">
      <div className="flex items-center gap-2 text-sm text-muted-foreground">
        <Button variant="ghost" size="sm" asChild>
          <Link to="/collections">
            <ArrowLeft size={15} /> {nl ? "Collecties" : "Collections"}
          </Link>
        </Button>
        <span>/</span>
        <span className="font-mono">{owner}/{slug}</span>
      </div>
      <div className="flex flex-col gap-4 md:flex-row md:items-start md:justify-between">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight flex items-center gap-2">
            <BookOpen size={24} /> {c.title}
          </h1>
          <p className="mt-1 text-sm text-muted-foreground max-w-3xl">{c.description || (nl ? "Geen omschrijving." : "No description.")}</p>
          <div className="mt-2 flex items-center gap-2">
            <Badge variant={c.private ? "outline" : "success"}>{c.private ? "Private" : "Public"}</Badge>
            <span className="text-xs text-muted-foreground">
              {c.owner} · {nl ? "bijgewerkt" : "updated"} {fmtDate(c.updated)}
            </span>
          </div>
        </div>
        <div className="flex items-center gap-2">
          <Button size="sm" onClick={() => setAddOpen(true)}>
            <Plus size={15} /> {nl ? "Item toevoegen" : "Add item"}
          </Button>
          <Button size="sm" variant="outline" onClick={() => setEditOpen(true)}>
            <Settings2 size={15} />
          </Button>
          <Button size="sm" variant="ghost" onClick={() => remove.mutate()} disabled={remove.isPending} aria-label={nl ? "Collectie verwijderen" : "Delete collection"}>
            <Trash2 size={15} />
          </Button>
        </div>
      </div>
      {remove.error ? <Alert variant="destructive"><AlertDescription>{remove.error.message}</AlertDescription></Alert> : null}
      {c.items.length === 0 ? (
        <Card>
          <CardContent className="py-12 text-center text-sm text-muted-foreground">
            {nl ? "Deze collectie is nog leeg." : "This collection is empty."}
          </CardContent>
        </Card>
      ) : (
        <div className="flex flex-col gap-3">
          {[...c.items]
            .sort((a, b) => a.position - b.position)
            .map((it) => (
              <Card key={it.id}>
                <CardContent className="pt-4 flex flex-wrap items-center justify-between gap-3">
                  <div className="flex items-start gap-3 min-w-0">
                    <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-muted">
                      {it.item_type === "dataset" ? <Boxes size={17} /> : <Cpu size={17} />}
                    </div>
                    <div className="min-w-0">
                      <Link
                        to={`/${it.item_type === "dataset" ? "datasets" : "models"}/${it.item_id.split("/").map(encodeURIComponent).join("/")}`}
                        className="font-mono text-sm font-medium hover:text-primary break-all"
                      >
                        {it.item_id}
                      </Link>
                      <div className="flex flex-wrap items-center gap-2 mt-0.5">
                        <Badge variant="outline">{it.item_type}</Badge>
                        {it.note ? <span className="text-xs text-muted-foreground">{it.note}</span> : null}
                      </div>
                    </div>
                  </div>
                  <Button size="sm" variant="ghost" onClick={() => removeItem.mutate(it.id)} aria-label={nl ? "Item verwijderen" : "Remove item"}>
                    <Trash2 size={14} />
                  </Button>
                </CardContent>
              </Card>
            ))}
        </div>
      )}
      <CollectionDialog open={editOpen} onOpenChange={setEditOpen} existing={c} />
      <Dialog open={addOpen} onOpenChange={setAddOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{nl ? "Item toevoegen" : "Add item"}</DialogTitle>
            <DialogDescription>{nl ? "Voeg een model of dataset toe aan deze collectie." : "Add a model or dataset to this collection."}</DialogDescription>
          </DialogHeader>
          <form onSubmit={submitItem} className="flex flex-col gap-4">
            <Field>
              <FieldLabel htmlFor="item-type">{nl ? "Type" : "Type"}</FieldLabel>
              <NativeSelect id="item-type" value={itemType} onChange={(e) => setItemType(e.target.value)}>
                <NativeSelectOption value="model">Model</NativeSelectOption>
                <NativeSelectOption value="dataset">Dataset</NativeSelectOption>
              </NativeSelect>
            </Field>
            <Field>
              <FieldLabel htmlFor="item-id">{nl ? "Repository" : "Repository"}</FieldLabel>
              <Input id="item-id" required value={itemId} onChange={(e) => setItemId(e.target.value)} placeholder="acme/tiny-llm" />
            </Field>
            <Field>
              <FieldLabel htmlFor="item-note">{nl ? "Notitie" : "Note"}</FieldLabel>
              <Input id="item-note" value={note} onChange={(e) => setNote(e.target.value)} />
            </Field>
            {add.error ? <Alert variant="destructive"><AlertDescription>{add.error.message}</AlertDescription></Alert> : null}
            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => setAddOpen(false)}>
                {nl ? "Annuleren" : "Cancel"}
              </Button>
              <Button type="submit" disabled={!itemId.trim() || add.isPending}>
                {nl ? "Toevoegen" : "Add"}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </section>
  );
}
