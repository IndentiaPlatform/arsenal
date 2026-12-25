import { useId, useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Network } from "lucide-react";
import { Button } from "@indentia/ui/primitives/button";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { queries, type RepositoryConfig } from "../api";
import { transfers, type DockerRoute } from "../api/transfers";
import { useI18n } from "../i18n/i18n";
import { dockerConnectorOf } from "../setmeup/model";
import { SwitchField, TextField } from "./fields";

export function DockerRouting({ config }: { config: RepositoryConfig }) {
  const nl = useI18n().locale === "nl";
  const cache = useQueryClient();
  const id = useId();
  const route = config.dockerRouting as DockerRoute;
  const [path, setPath] = useState(route.usePath);
  const [host, setHost] = useState(route.connectorHost ?? "");
  const [fallback, setFallback] = useState(route.fallback ?? "");
  const port = dockerConnectorOf(config)?.port;
  const canChangePath = config.dockerPathEnabled === false || route.usePath;
  const save = useMutation({
    mutationFn: () =>
      transfers.dockerRoute(config.key, {
        usePath: path,
        connectorHost: host.trim() || null,
        fallback: fallback.trim() || null,
      }),
    onSuccess: () => cache.invalidateQueries({ queryKey: queries.repository(config.key).queryKey }),
  });
  const clean =
    path === route.usePath && host.trim() === (route.connectorHost ?? "") && fallback.trim() === (route.fallback ?? "");
  return (
    <FormSectionCard icon={Network} title={nl ? "Docker-adres en uitwijk" : "Docker address and fallback"}>
      <div className="flex flex-col gap-3">
        {canChangePath && (
          <SwitchField
            id={id + "-path"}
            label={nl ? "Ook via het repositorypad op de hoofdhost" : "Also serve the repository path on the main host"}
            checked={path}
            onChange={setPath}
            hint={nl ? "De bestaande Nexus-poort blijft actief." : "The existing Nexus port remains active."}
          />
        )}
        {(path || !canChangePath) && (
          <code className="break-all text-xs">
            docker pull {window.location.host}/{config.key}/&lt;image&gt;:&lt;tag&gt;
          </code>
        )}
        {port && (
          <TextField
            id={id + "-host"}
            value={host}
            label={nl ? "Host voor HTTP-poort " + port : "Host for HTTP port " + port}
            onChange={setHost}
            hint={
              nl
                ? "DNS-naam of IPv4 zonder poort. Leeg gebruikt de serverinstelling."
                : "DNS name or IPv4 without port. Leave blank for the server default."
            }
          />
        )}
        {config.rclass === "local" && (
          <TextField
            id={id + "-fallback"}
            value={fallback}
            onChange={setFallback}
            label={nl ? "Bij ontbrekend image ophalen via" : "When an image is missing, fetch via"}
            hint={
              nl
                ? "Bijvoorbeeld homelab-proxy/docker-hosted. Gebruik een remote Docker-repository, in één richting. De client heeft op beide repositories leesrecht nodig. Leeg schakelt uitwijk uit."
                : "Example: homelab-proxy/docker-hosted. Use a remote Docker repository in one direction. Clients need read access to both repositories. Leave blank to disable."
            }
          />
        )}
        <div className="flex items-center gap-2">
          <Button type="button" size="sm" disabled={clean || save.isPending} onClick={() => save.mutate()}>
            {nl ? "Routering opslaan" : "Save routing"}
          </Button>
          {save.isError && <p role="alert">{save.error.message}</p>}
          {save.isSuccess && clean && <span role="status">{nl ? "Opgeslagen" : "Saved"}</span>}
        </div>
      </div>
    </FormSectionCard>
  );
}
