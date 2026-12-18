/**
 * Public keys tab of `/admin/security/keys` (task 9.4): trusted keys that
 * verify signed content (alias + armored GPG or PEM public key). The API
 * offers list and add; there is no delete call.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Plus } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { DataTable } from "@indentia/ui/ops/data";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { trustedKeys, type TrustedKey } from "../api";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import { TextField } from "../repositories/fields";
import { message, StatusLine } from "../settings/shared";
import { NAME_KEYS } from "./KeyPairsTab";
import { materialProblem, nameProblem, PEM_PUBLIC, PGP_PUBLIC } from "./keysModel";
import { ExpiryCell, keyQueries, MaterialField, useDate, useKeysMutation } from "./keysShared";

export function TrustedKeysTab() {
  const { t } = useI18n();
  const keys = useQuery(keyQueries.trusted());
  const date = useDate();
  const [adding, setAdding] = useState(false);
  const [done, setDone] = useState("");

  const columns = useMemo<ColumnDef<TrustedKey, unknown>[]>(
    () => [
      { id: "alias", accessorFn: (k) => k.alias ?? "", header: t("keys.col.alias"), cell: ({ row }) => <span className="font-medium">{row.original.alias || "–"}</span> },
      { id: "kid", accessorFn: (k) => k.kid ?? "", header: t("keys.col.kid"), cell: ({ row }) => <code className="text-xs">{row.original.kid || "–"}</code> },
      {
        id: "fingerprint",
        accessorFn: (k) => k.fingerprint ?? "",
        header: t("keys.col.fingerprint"),
        enableSorting: false,
        cell: ({ row }) => <code className="break-all text-xs">{row.original.fingerprint || "–"}</code>,
      },
      { id: "issuedBy", accessorFn: (k) => k.issued_by ?? "", header: t("keys.col.issuedBy"), cell: ({ row }) => row.original.issued_by || "–" },
      { id: "issuedOn", accessorFn: (k) => String(k.issued_on ?? ""), header: t("keys.col.issuedOn"), cell: ({ row }) => date(row.original.issued_on) },
      { id: "validUntil", accessorFn: (k) => String(k.valid_until ?? ""), header: t("keys.col.validUntil"), cell: ({ row }) => <ExpiryCell until={row.original.valid_until} /> },
    ],
    [t, date],
  );

  // Adding is hidden on a server that does not route it; the list stays.
  const addButton = served("POST /artifactory/api/security/keys/trusted") ? (
    <Button type="button" onClick={() => setAdding(true)}>
      <Plus aria-hidden="true" />
      {t("keys.trusted.add")}
    </Button>
  ) : null;

  let body;
  if (keys.isPending) body = <Loading />;
  else if (keys.isError) body = <ErrorState error={keys.error} onRetry={() => void keys.refetch()} />;
  else if (keys.data.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("keys.trusted.empty")}</EmptyTitle>
          <EmptyDescription>{t("keys.trusted.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{addButton}</EmptyContent>
      </Empty>
    );
  else body = <DataTable columns={columns} data={keys.data} getRowId={(k) => k.kid || k.alias || ""} />;

  return (
    <section aria-label={t("keys.tab.trusted")} className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm text-muted-foreground">{t("keys.trusted.intro")}</p>
        {keys.isSuccess && keys.data.length > 0 ? addButton : null}
      </div>
      <StatusLine text={done} />
      {body}
      {adding ? (
        <AddTrustedDialog
          taken={(keys.data ?? []).map((k) => k.alias ?? "").filter(Boolean)}
          onClose={() => setAdding(false)}
          onSaved={(alias) => {
            setDone(t("keys.trusted.added", { alias }));
            setAdding(false);
          }}
        />
      ) : null}
    </section>
  );
}

function AddTrustedDialog({ taken, onClose, onSaved }: { taken: string[]; onClose: () => void; onSaved: (alias: string) => void }) {
  const { t } = useI18n();
  const id = useId();
  const [alias, setAlias] = useState("");
  const [key, setKey] = useState("");
  const [tried, setTried] = useState(false);
  const aliasProblem = nameProblem(alias, taken);
  const keyProblem = materialProblem(key, [PGP_PUBLIC, PEM_PUBLIC]);
  const save = useKeysMutation((v: { alias: string; key: string }) => trustedKeys.add(v.alias, v.key), (v) => onSaved(v.alias));
  const show = <P extends string>(p: P | undefined) => (p === "required" && !tried ? undefined : p);
  const a = show(aliasProblem);
  const k = show(keyProblem);
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
        <form
          noValidate
          aria-label={t("keys.trusted.add")}
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            setTried(true);
            if (!aliasProblem && !keyProblem && !save.isPending) save.mutate({ alias: alias.trim(), key: key.trim() });
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("keys.trusted.add")}</DialogTitle>
            <DialogDescription>{t("keys.trusted.dialog.hint")}</DialogDescription>
          </DialogHeader>
          <TextField id={`${id}-alias`} label={t("keys.field.alias")} value={alias} onChange={setAlias} error={a ? t(NAME_KEYS[a]) : undefined} autoComplete="off" />
          <MaterialField
            id={`${id}-key`}
            label={t("keys.field.publicKey")}
            value={key}
            onChange={setKey}
            hint={t("keys.trusted.key.hint")}
            placeholder="-----BEGIN PGP PUBLIC KEY BLOCK-----"
            error={k ? t(k === "required" ? "keys.problem.required" : "keys.problem.anyPublic") : undefined}
          />
          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(save.error)}</AlertDescription>
            </Alert>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("settings.saving") : t("keys.trusted.save")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
