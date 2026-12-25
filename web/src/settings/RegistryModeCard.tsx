import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { registryMode } from "../api/registryMode";
import { useI18n } from "../i18n/i18n";
import { ConfirmAction } from "../components/ConfirmAction";
import { ErrorState, Loading } from "../components/State";

const queryKey = ["registry-mode"];

export function RegistryModeCard() {
  const nl = useI18n().locale === "nl";
  const client = useQueryClient();
  const mode = useQuery({
    queryKey,
    queryFn: ({ signal }) => registryMode.status(signal),
    refetchInterval: 30000,
    retry: false,
  });
  const save = useMutation({
    mutationFn: registryMode.change,
    onMutate: () => client.cancelQueries({ queryKey }),
    onSuccess: (next) => client.setQueryData(queryKey, next),
    onSettled: () => client.invalidateQueries({ queryKey }),
  });
  const frozen = mode.data?.read_only;
  const action = frozen
    ? nl ? "Schrijven hervatten" : "Resume writes"
    : nl ? "Alleen-lezen inschakelen" : "Enable read-only mode";
  const detail = frozen
    ? nl ? "Alle repositories accepteren weer wijzigingen." : "All repositories will accept changes again."
    : nl
      ? "Uploads, verwijderingen en configuratiewijzigingen worden op alle nodes geweigerd. Downloaden en aanmelden blijven mogelijk."
      : "All nodes will refuse uploads, deletions and configuration changes. Downloads and sign-in remain available.";

  return (
    <Card>
      <CardHeader>
        <CardTitle>{nl ? "Schrijftoegang registry" : "Registry write access"}</CardTitle>
        <CardDescription>{nl ? "Dit geldt voor alle repositories van deze installatie." : "Applies to every repository on this installation."}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col items-start gap-3">
        {mode.isError ? <ErrorState error={mode.error} onRetry={() => mode.refetch()} /> : mode.isPending ? <Loading /> : (
          <>
            <p role="status" className="text-sm">
              <strong>{frozen ? (nl ? "Alleen-lezen" : "Read-only") : (nl ? "Lezen en schrijven" : "Read and write")}</strong>
              {mode.data.multi_node && (nl ? " · Coördinatie tussen nodes actief" : " · Multi-node coordination enabled")}
            </p>
            {/* Another admin can change the setting while this dialog is open. */}
            <ConfirmAction
              key={String(frozen)}
              label={action}
              subject={detail}
              pending={save.isPending}
              action={() => save.mutate(!frozen)}
            />
          </>
        )}
        {save.isError && <ErrorState error={save.error} />}
      </CardContent>
    </Card>
  );
}
