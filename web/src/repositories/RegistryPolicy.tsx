import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ShieldCheck } from "lucide-react";
import { useId, useState } from "react";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { Button } from "@indentia/ui/primitives/button";
import type { RepositoryConfig } from "../api";
import { registryPolicy, type RegistryPolicy } from "../api/registryPolicy";
import { useI18n } from "../i18n/i18n";
import { TextField, SwitchField } from "./fields";

const policyKey = (repo: string) => ["registry-policy", repo] as const;

export function RegistryPolicyCard({ config }: { config: RepositoryConfig }) {
  const nl = useI18n().locale === "nl";
  const repo = config.key;
  const enabled =
    ["local", "federated"].includes(config.rclass) &&
    ["docker", "oci", "podman", "buildx", "oras"].includes(config.packageType.toLowerCase());
  const policy = useQuery({ queryKey: policyKey(repo), enabled, queryFn: ({ signal }) => registryPolicy.read(repo, signal) });
  if (!enabled) return null;
  return (
    <FormSectionCard icon={ShieldCheck} title={nl ? "Containerbeleid" : "Container policy"}>
      {policy.isError ? (
        <p role="alert">
          {nl ? "Beleid laden mislukt." : "Could not load policy."} {policy.error.message}
        </p>
      ) : policy.data ? (
        <PolicyFields key={repo} repo={repo} current={policy.data} />
      ) : (
        <p role="status">{nl ? "Beleid laden…" : "Loading policy…"}</p>
      )}
    </FormSectionCard>
  );
}

const pemBlocks = /-----BEGIN PUBLIC KEY-----[\s\S]*?-----END PUBLIC KEY-----/g;

function PolicyFields({ repo, current }: { repo: string; current: RegistryPolicy }) {
  const nl = useI18n().locale === "nl";
  const id = useId();
  const client = useQueryClient();
  const [tags, setTags] = useState(current.immutableTags.join("\n"));
  const [required, setRequired] = useState(current.requireSignature);
  const [keys, setKeys] = useState(current.trustedPublicKeys.join("\n"));
  const immutableTags = tags
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter(Boolean);
  const trustedPublicKeys = keys.match(pemBlocks) ?? [];
  const badTags = immutableTags.length > 64 || immutableTags.some((p) => !/^[-a-zA-Z0-9._?*]{1,128}$/.test(p));
  const badKeys = keys.replace(pemBlocks, "").trim() !== "" || trustedPublicKeys.length > 8 || (required && !trustedPublicKeys.length);
  const draft = { immutableTags, requireSignature: required, trustedPublicKeys };
  const dirty =
    required !== current.requireSignature ||
    immutableTags.join("\n") !== current.immutableTags.join("\n") ||
    trustedPublicKeys.join("\n") !== current.trustedPublicKeys.map((pem) => pem.trim()).join("\n");
  const save = useMutation({
    mutationFn: () => registryPolicy.replace(repo, draft),
    onSuccess: (data) => client.setQueryData(policyKey(repo), data),
  });
  return (
    <div className="flex flex-col gap-4">
      <TextField
        id={id + "-tags"}
        label={nl ? "Onwijzigbare tags" : "Immutable tags"}
        multiline
        value={tags}
        disabled={save.isPending}
        onChange={setTags}
        hint={
          nl
            ? "Eén patroon per regel. release-* en v?.0 voorkomen wijzigen en verwijderen. Opnieuw publiceren met dezelfde digest blijft mogelijk."
            : "One pattern per line. release-* and v?.0 prevent moving and deleting matching tags. Publishing the same digest again is allowed."
        }
        error={
          badTags
            ? nl
              ? "Gebruik maximaal 64 tagpatronen met letters, cijfers, punt, streepje, _, * en ?."
              : "Use up to 64 patterns with letters, digits, dot, dash, _, * and ?."
            : undefined
        }
      />
      <SwitchField
        id={id + "-required"}
        label={nl ? "Ondertekende images verplichten" : "Require signed images"}
        disabled={save.isPending}
        checked={required}
        onChange={setRequired}
        hint={
          nl
            ? "Arsenal blokkeert pulls zonder geldige Cosign-handtekening. Onderteken bij meerdere platformen ook iedere platformimage."
            : "Arsenal blocks pulls without a valid Cosign signature. For multi-platform images, sign each platform image too."
        }
      />
      <TextField
        id={id + "-keys"}
        label={nl ? "Vertrouwde openbare sleutels (PEM)" : "Trusted public keys (PEM)"}
        multiline
        disabled={save.isPending}
        value={keys}
        onChange={setKeys}
        hint={
          nl
            ? "Plak alleen openbare Cosign-sleutels. Voeg bij rotatie eerst de nieuwe sleutel toe."
            : "Paste only Cosign public keys. Add the new key before retiring an old one."
        }
        error={badKeys ? (nl ? "Geef één tot acht openbare PEM-sleutels op." : "Provide one to eight public PEM keys.") : undefined}
      />
      <div>
        <Button type="button" variant="outline" disabled={!dirty || badTags || badKeys || save.isPending} onClick={() => save.mutate()}>
          {nl ? "Containerbeleid opslaan" : "Save container policy"}
        </Button>
      </div>
      {save.isError ? (
        <p role="alert">{save.error.message}</p>
      ) : save.isSuccess && !dirty ? (
        <p role="status">{nl ? "Containerbeleid opgeslagen." : "Container policy saved."}</p>
      ) : null}
    </div>
  );
}
