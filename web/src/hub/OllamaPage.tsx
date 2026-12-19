import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { KeyRound, Plus, Terminal, Trash2 } from "lucide-react";
import { useMemo, useState, type FormEvent } from "react";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Badge } from "@indentia/ui/primitives/badge";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@indentia/ui/primitives/table";
import { Textarea } from "@indentia/ui/primitives/textarea";
import { hub } from "../api/hub";
import { CopyButton } from "../components/CopyButton";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { fmtDate, fmtBytes } from "./shared";

export function OllamaPage() {
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const host = typeof window !== "undefined" ? window.location.host : "localhost";
  const origin = typeof window !== "undefined" ? window.location.origin : "";
  const [name, setName] = useState("");
  const [pubkey, setPubkey] = useState("");
  const [model, setModel] = useState("");
  const keys = useQuery({ queryKey: ["hub-ollama-keys"], queryFn: () => hub.ollamaKeys.list(), retry: false });
  const repos = useQuery({ queryKey: ["hub-repos", "model"], queryFn: () => hub.repos.list({ type: "model" }) });
  const models = useMemo(() => repos.data?.items ?? [], [repos.data]);
  const selected = model || models[0]?.path || "";
  const selectedRepo = models.find((m) => m.path === selected);
  const quants = useQuery({
    queryKey: ["hub-ollama-quants", selected],
    queryFn: () => hub.models.quants(selectedRepo!.namespace, selectedRepo!.name),
    enabled: !!selectedRepo,
    retry: false,
  });
  const addKey = useMutation({
    mutationFn: () => hub.ollamaKeys.add({ name: name.trim() || "ollama", public_key: pubkey.trim() }),
    onSuccess: () => {
      setPubkey("");
      setName("");
      void client.invalidateQueries({ queryKey: ["hub-ollama-keys"] });
    },
  });
  const removeKey = useMutation({
    mutationFn: (id: string) => hub.ollamaKeys.remove(id),
    onSuccess: () => void client.invalidateQueries({ queryKey: ["hub-ollama-keys"] }),
  });
  function submitKey(e: FormEvent) {
    e.preventDefault();
    if (!pubkey.trim() || addKey.isPending) return;
    addKey.mutate();
  }
  const quantTags = quants.data?.quants?.length ? quants.data.quants : [{ quant: "latest", total_bytes: 0, files: [] }];
  return (
    <section className="flex flex-col gap-5">
      <PageHeading
        icon={<Terminal />}
        title="Ollama & LM Studio"
        description={
          nl
            ? "Gebruik Arsenal-modellen rechtstreeks in Ollama en LM Studio, met Ed25519-sleutelregistratie."
            : "Use Arsenal models directly in Ollama and LM Studio, with Ed25519 key registration."
        }
      />
      <div className="grid gap-5 lg:grid-cols-2">
        <Card>
          <CardHeader>
            <CardTitle className="text-base flex items-center gap-2">
              <Terminal size={17} /> Ollama registry
            </CardTitle>
            <CardDescription>
              {nl ? "Kies een model en kopieer het pull-commando." : "Pick a model and copy the pull command."}
            </CardDescription>
          </CardHeader>
          <CardContent className="flex flex-col gap-3">
            <NativeSelect aria-label="Model" value={selected} onChange={(e) => setModel(e.target.value)}>
              {models.length === 0 ? <NativeSelectOption value="">{nl ? "Geen modellen" : "No models"}</NativeSelectOption> : null}
              {models.map((m) => (
                <NativeSelectOption key={m.path} value={m.path}>
                  {m.path}
                </NativeSelectOption>
              ))}
            </NativeSelect>
            {quants.isError ? (
              <p className="text-sm text-muted-foreground">{nl ? "Geen GGUF-kwantisaties gevonden." : "No GGUF quantizations found."}</p>
            ) : (
              <div className="flex flex-col gap-2">
                {quantTags.map((q) => {
                  const cmd = `ollama pull ${host}/${selected}:${q.quant}`;
                  return (
                    <div key={q.quant} className="flex items-center justify-between gap-2 rounded-md border p-2">
                      <div className="min-w-0">
                        <div className="flex items-center gap-2">
                          <Badge variant={q.quant === "latest" ? "outline" : "secondary"}>{q.quant}</Badge>
                          {q.total_bytes ? <span className="text-xs text-muted-foreground">{fmtBytes(q.total_bytes)}</span> : null}
                        </div>
                        <code className="block text-xs break-all mt-1">{cmd}</code>
                      </div>
                      <CopyButton text={cmd} label={nl ? "Commando kopiëren" : "Copy command"} />
                    </div>
                  );
                })}
              </div>
            )}
            <Alert>
              <AlertDescription className="text-xs">
                {nl
                  ? "Voor interne of privé-modellen: registreer je Ollama-sleutel (id_ed25519.pub) hieronder. Ollama vraagt dan automatisch een token op."
                  : "For internal or private models, register your Ollama key (id_ed25519.pub) below. Ollama will request a token automatically."}
              </AlertDescription>
            </Alert>
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle className="text-base flex items-center gap-2">
              <KeyRound size={17} /> {nl ? "Ollama-sleutels" : "Ollama keys"}
            </CardTitle>
            <CardDescription>
              {nl ? "Publieke Ed25519-sleutels van Ollama-clients." : "Public Ed25519 keys of Ollama clients."}
            </CardDescription>
          </CardHeader>
          <CardContent className="flex flex-col gap-4">
            {keys.isError ? (
              <ErrorState error={keys.error} onRetry={() => void keys.refetch()} />
            ) : keys.isPending ? (
              <Loading />
            ) : keys.data.keys.length === 0 ? (
              <p className="text-sm text-muted-foreground">{nl ? "Nog geen sleutels geregistreerd." : "No keys registered yet."}</p>
            ) : (
              <div className="rounded-lg border overflow-x-auto">
                <Table>
                  <TableHeader>
                    <TableRow>
                      <TableHead>{nl ? "Naam" : "Name"}</TableHead>
                      <TableHead>{nl ? "Sleutel" : "Key"}</TableHead>
                      <TableHead>{nl ? "Aangemaakt" : "Created"}</TableHead>
                      <TableHead />
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {keys.data.keys.map((k) => (
                      <TableRow key={k.id}>
                        <TableCell className="text-sm">{k.name}</TableCell>
                        <TableCell className="font-mono text-[11px] max-w-40 truncate">{k.public_key}</TableCell>
                        <TableCell className="text-xs">{fmtDate(k.created)}</TableCell>
                        <TableCell className="text-right">
                          <Button size="sm" variant="ghost" onClick={() => removeKey.mutate(k.id)} aria-label={nl ? "Sleutel verwijderen" : "Remove key"}>
                            <Trash2 size={14} />
                          </Button>
                        </TableCell>
                      </TableRow>
                    ))}
                  </TableBody>
                </Table>
              </div>
            )}
            <form onSubmit={submitKey} className="flex flex-col gap-3 rounded-lg border p-3">
              <Field>
                <FieldLabel htmlFor="ollama-key-name">{nl ? "Naam" : "Name"}</FieldLabel>
                <Input id="ollama-key-name" value={name} onChange={(e) => setName(e.target.value)} placeholder="laptop" />
              </Field>
              <Field>
                <FieldLabel htmlFor="ollama-key">{nl ? "Publieke sleutel" : "Public key"}</FieldLabel>
                <Textarea
                  id="ollama-key"
                  rows={2}
                  value={pubkey}
                  onChange={(e) => setPubkey(e.target.value)}
                  placeholder="ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA…"
                  className="font-mono text-xs"
                />
              </Field>
              {addKey.error ? <Alert variant="destructive"><AlertDescription>{addKey.error.message}</AlertDescription></Alert> : null}
              <Button type="submit" size="sm" disabled={!pubkey.trim() || addKey.isPending}>
                <Plus size={14} /> {nl ? "Sleutel registreren" : "Register key"}
              </Button>
            </form>
          </CardContent>
        </Card>
      </div>

      <Card>
        <CardHeader>
          <CardTitle className="text-base">LM Studio</CardTitle>
          <CardDescription>
            {nl ? "LM Studio leest modellen uit een map per publisher/repo." : "LM Studio reads models from a folder laid out per publisher/repo."}
          </CardDescription>
        </CardHeader>
        <CardContent className="flex flex-col gap-3 text-sm">
          <p className="text-muted-foreground">
            {nl
              ? "Download een model naar de LM Studio-modellenmap; de mapstructuur is <publisher>/<repo>/<bestanden>."
              : "Download a model into the LM Studio models folder; the layout is <publisher>/<repo>/<files>."}
          </p>
          <div className="flex items-start justify-between gap-2 rounded-md bg-muted p-2">
            <code className="text-xs break-all">
              HF_ENDPOINT={origin} hf download {selected || "ns/model"} --local-dir ~/.lmstudio/models/{selected || "ns/model"}
            </code>
            <CopyButton
              text={`HF_ENDPOINT=${origin} hf download ${selected || "ns/model"} --local-dir ~/.lmstudio/models/${selected || "ns/model"}`}
              label={nl ? "LM Studio-commando kopiëren" : "Copy LM Studio command"}
            />
          </div>
          <p className="text-xs text-muted-foreground">
            {nl
              ? "Dezelfde HF-cache en HF_ENDPOINT werken ook voor Python-bibliotheken zoals transformers en datasets."
              : "The same HF cache and HF_ENDPOINT also work for Python libraries such as transformers and datasets."}
          </p>
        </CardContent>
      </Card>
    </section>
  );
}
