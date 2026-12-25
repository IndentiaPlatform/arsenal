import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { transfers, type LocalRepo, type Subscription, type TransferPeer } from "../api/transfers";
import { useI18n } from "../i18n/i18n";

async function loadRepositories(signal: AbortSignal) {
  const repos: LocalRepo[] = [];
  for (let page = 1; ; page++) {
    const { items, pagination } = await transfers.repositories(page, signal);
    repos.push(...items);
    if (!items.length || repos.length >= pagination.total) break;
  }
  return repos.filter((r) => r.repo_type === "local").sort((a, b) => a.key.localeCompare(b.key));
}

export function RetryTransfer({ id }: { id: string }) {
  const nl = useI18n().locale === "nl";
  const cache = useQueryClient();
  const retry = useMutation({
    mutationFn: () => transfers.retry(id),
    onSuccess: () => cache.invalidateQueries({ queryKey: ["transfers", "tasks"] }),
  });
  return (
    <>
      <Button
        size="sm"
        type="button"
        variant="outline"
        disabled={retry.isPending || retry.isSuccess}
        onClick={() => retry.mutate()}
      >
        {nl ? "Opnieuw proberen" : "Retry push"}
      </Button>
      {retry.isError && <p role="alert">{retry.error.message}</p>}
    </>
  );
}

function SubscriptionEditor({ peer, repo, current }: { peer: string; repo: LocalRepo; current?: Subscription }) {
  const nl = useI18n().locale === "nl";
  const cache = useQueryClient();
  const [mode, setMode] = useState(current?.effective === "active" ? (current.replication_mode ?? "push") : "none");
  const [schedule, setSchedule] = useState(current?.replication_schedule ?? "0 * * * *");
  const save = useMutation({
    mutationFn: () =>
      transfers.subscribe(peer, {
        repository_id: repo.id,
        sync_enabled: mode !== "none",
        replication_mode: mode,
        replication_schedule: mode === "mirror" ? schedule.trim() : null,
        replication_filter: current?.replication_filter ?? null,
      }),
    onSuccess: () => cache.invalidateQueries({ queryKey: ["peer-subscriptions", peer] }),
  });
  const sync = useMutation({
    mutationFn: () => transfers.sync(peer, repo.id),
    onSuccess: () => {
      void cache.invalidateQueries({ queryKey: ["peer-subscriptions", peer] });
      void cache.invalidateQueries({ queryKey: ["transfers"] });
    },
  });
  return (
    <div className="flex flex-col gap-3">
      <label>
        {nl ? "Replicatiemodus" : "Replication mode"}
        <NativeSelect value={mode} onChange={(e) => setMode(e.target.value)}>
          <NativeSelectOption value="push">{nl ? "Nieuwe uploads" : "New uploads"}</NativeSelectOption>
          <NativeSelectOption value="mirror">
            {nl ? "Uploads en periodieke controle" : "Uploads and scheduled catch-up"}
          </NativeSelectOption>
          <NativeSelectOption value="none">{nl ? "Uit" : "Off"}</NativeSelectOption>
        </NativeSelect>
      </label>
      {mode === "mirror" && (
        <label>
          Cron (UTC)
          <Input value={schedule} onChange={(e) => setSchedule(e.target.value)} />
        </label>
      )}
      <div className="flex flex-wrap gap-2">
        <Button
          type="button"
          disabled={save.isPending || sync.isPending || (mode === "mirror" && !schedule.trim())}
          onClick={() => save.mutate()}
        >
          {nl ? "Abonnement opslaan" : "Save subscription"}
        </Button>
        <Button
          type="button"
          variant="outline"
          disabled={current?.effective !== "active" || save.isPending || sync.isPending}
          onClick={() => sync.mutate()}
        >
          {nl ? "Ontbrekende bestanden inplannen" : "Queue missing files"}
        </Button>
      </div>
      {current?.last_replicated_at && (
        <p>
          {nl ? "Laatst ingepland" : "Last queued"} ·{" "}
          {new Date(current.last_replicated_at).toLocaleString(nl ? "nl-NL" : "en-GB")}
        </p>
      )}
      {save.isSuccess && <p role="status">{nl ? "Abonnement opgeslagen" : "Subscription saved"}</p>}
      {sync.isSuccess && (
        <p role="status">
          {sync.data.tasks_queued} {nl ? "taken ingepland" : "tasks queued"}
        </p>
      )}
      {(sync.error || save.error) && <p role="alert">{(sync.error ?? save.error)?.message}</p>}
    </div>
  );
}

function ManagePeers({ peers }: { peers: TransferPeer[] }) {
  const nl = useI18n().locale === "nl";
  const cache = useQueryClient();
  const [peer, setPeer] = useState(peers[0]?.id ?? "");
  const [repo, setRepo] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const subscriptions = useQuery({
    queryKey: ["peer-subscriptions", peer],
    enabled: !!peer,
    queryFn: ({ signal }) => transfers.subscriptions(peer, signal),
  });
  const repositories = useQuery({
    queryKey: ["peer-repositories"],
    enabled: !!peer,
    queryFn: ({ signal }) => loadRepositories(signal),
  });
  const selected = repositories.data?.find((r) => r.id === repo);
  const current = subscriptions.data?.find((s) => s.repository_id === repo);
  async function register(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const values = new FormData(form);
    setBusy(true);
    setError(false);
    try {
      const endpoint = new URL(String(values.get("endpoint")));
      if (endpoint.protocol !== "https:" || endpoint.username || endpoint.password || endpoint.search || endpoint.hash)
        throw Error();
      const p = await transfers.register({
        name: String(values.get("peer")).trim(),
        endpoint_url: endpoint.href.replace(/\/$/, ""),
        api_key: String(values.get("key")),
      });
      form.reset();
      await cache.invalidateQueries({ queryKey: ["transfers", "live"] });
      setPeer(p.id);
      setRepo("");
    } catch {
      setError(true);
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="mt-4 grid gap-6 md:grid-cols-2">
      <div className="flex flex-col gap-3">
        <label>
          {nl ? "Doelserver" : "Destination"}
          <NativeSelect
            value={peer}
            onChange={(e) => {
              setPeer(e.target.value);
              setRepo("");
            }}
          >
            <NativeSelectOption value="">—</NativeSelectOption>
            {peers.map((p) => (
              <NativeSelectOption key={p.id} value={p.id}>
                {p.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </label>
        {peer && (
          <label>
            Repository
            <NativeSelect value={repo} onChange={(e) => setRepo(e.target.value)}>
              <NativeSelectOption value="">—</NativeSelectOption>
              {repositories.data?.map((r) => (
                <NativeSelectOption key={r.id} value={r.id}>
                  {r.key}
                  {subscriptions.data?.some((s) => s.repository_id === r.id && s.effective === "active") ? " ✓" : ""}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </label>
        )}
        {peer && (subscriptions.isPending || repositories.isPending) && (
          <p role="status">{nl ? "Laden…" : "Loading…"}</p>
        )}
        {peer && (subscriptions.isError || repositories.isError) && (
          <p role="alert">{nl ? "Abonnementen niet geladen" : "Failed to load subscriptions"}</p>
        )}
        {peer && selected && subscriptions.isSuccess && (
          <SubscriptionEditor key={peer + repo} peer={peer} repo={selected} current={current} />
        )}
      </div>
      <form className="flex flex-col gap-3" onSubmit={register}>
        <strong>{nl ? "Server koppelen" : "Connect a server"}</strong>
        <label>
          {nl ? "Naam" : "Name"}
          <Input name="peer" required />
        </label>
        <label>
          HTTPS URL
          <Input name="endpoint" type="url" required placeholder="https://registry.example.org" />
        </label>
        <label>
          {nl ? "API-sleutel van doelserver" : "Destination API key"}
          <Input name="key" type="password" autoComplete="new-password" required />
        </label>
        <Button variant="outline" disabled={busy} type="submit">
          {nl ? "Server toevoegen" : "Add server"}
        </Button>
        {error && (
          <p role="alert">
            {nl
              ? "Koppelen mislukt. Controleer het HTTPS-adres en de sleutel."
              : "Connection failed. Check the HTTPS URL and API key."}
          </p>
        )}
      </form>
    </div>
  );
}

export function PeerSettings({ peers }: { peers: TransferPeer[] }) {
  const [open, setOpen] = useState(false);
  const nl = useI18n().locale === "nl";
  return (
    <details className="rounded-lg border p-4" onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary className="cursor-pointer font-medium">
        {nl ? "Servers en replicatieabonnementen" : "Servers and replication subscriptions"}
      </summary>
      {open && <ManagePeers peers={peers} />}
    </details>
  );
}
