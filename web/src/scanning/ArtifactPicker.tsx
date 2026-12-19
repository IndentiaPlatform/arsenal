import { useQuery } from "@tanstack/react-query";
import { useDeferredValue, useMemo, useState } from "react";
import { Input } from "@indentia/ui/primitives/input";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { scanning, type ScanArtifact } from "../api/scanning";
import { useI18n } from "../i18n/i18n";
import { ErrorState } from "../components/State";

/**
 * Pick an artifact by searching on name, path or digest instead of pasting
 * the internal artifact UUID. The selected artifact's UUID is carried in
 * `value`; users only see human-readable coordinates.
 */
export function ArtifactPicker() {
  const nl = useI18n().locale === "nl";
  const [value, setValue] = useState<ScanArtifact | null>(null);
  const [term, setTerm] = useState("");
  const query = useDeferredValue(term.trim());
  const enabled = query.length >= 2;
  const results = useQuery({
    queryKey: ["scanning", "artifact-search", query],
    queryFn: () => scanning.artifacts(query),
    enabled,
    retry: false,
  });
  const options = useMemo(() => {
    const list = results.data ?? [];
    if (value && !list.some((a) => a.id === value.id)) return [value, ...list];
    return list;
  }, [results.data, value]);

  return (
    <div className="flex flex-col gap-3">
      <label>
        {nl ? "Artefact zoeken" : "Search artifact"}
        <Input
          value={term}
          onChange={(e) => setTerm(e.target.value)}
          placeholder={nl ? "Naam, pad of SHA-256…" : "Name, path or SHA-256…"}
          autoComplete="off"
        />
      </label>
      {enabled && results.isError ? (
        <ErrorState error={results.error} onRetry={() => void results.refetch()} />
      ) : null}
      {enabled && results.isPending ? (
        <p role="status" className="text-xs text-muted-foreground">
          {nl ? "Artefacten zoeken…" : "Searching artifacts…"}
        </p>
      ) : null}
      {enabled && results.isSuccess && options.length === 0 ? (
        <p className="text-xs text-muted-foreground">
          {nl ? "Geen artefacten gevonden. Probeer een andere zoekterm." : "No artifacts found. Try another search."}
        </p>
      ) : null}
      <label>
        {nl ? "Gevonden artefact" : "Artifact"}
        <NativeSelect
          value={value?.id ?? ""}
          onChange={(e) => {
            const found = options.find((a) => a.id === e.target.value) ?? null;
            setValue(found);
          }}
          disabled={!options.length}
          required
        >
          <NativeSelectOption value="">
            {enabled
              ? nl
                ? "Kies een artefact"
                : "Choose an artifact"
              : nl
                ? "Zoek hierboven om artefacten te vinden"
                : "Search above to find artifacts"}
          </NativeSelectOption>
          {options.map((a) => (
            <NativeSelectOption key={a.id} value={a.id}>
              {(a.name || a.path || a.id).slice(0, 80)}
              {a.repository_key ? ` · ${a.repository_key}` : ""}
              {a.version ? ` · ${a.version}` : ""}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </label>
      <input type="hidden" name="id" value={value?.id ?? ""} />
      {value ? (
        <div className="rounded-md border bg-muted/40 px-3 py-2 text-xs">
          <div className="font-medium">{value.name ?? value.path ?? value.id}</div>
          <div className="text-muted-foreground break-all">
            {[value.repository_key, value.path, value.version].filter(Boolean).join(" · ")}
          </div>
        </div>
      ) : null}
    </div>
  );
}
