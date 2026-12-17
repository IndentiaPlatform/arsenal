/**
 * Certificates tab of `/admin/security/keys` (task 9.4): client TLS
 * certificates that remote repositories present to their upstream. List with
 * subject, issuer, validity and fingerprint; add (alias + PEM with the
 * certificate and its private key); confirmed delete.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Plus, Trash2 } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { DataTable } from "@indentia/ui/ops/data";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { certificates, type CertificateInfo } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { TextField } from "../repositories/fields";
import { message, StatusLine } from "../settings/shared";
import { NAME_KEYS } from "./KeyPairsTab";
import { certificateProblem, nameProblem, type CertificateProblem } from "./keysModel";
import { ConfirmRemove, ExpiryCell, keyQueries, MaterialField, useDate, useKeysMutation } from "./keysShared";

const CERT_KEYS: Record<CertificateProblem, MessageKey> = {
  required: "keys.problem.required",
  format: "keys.problem.certificate",
  noKey: "keys.problem.certificateKey",
};

export function CertificatesTab() {
  const { t } = useI18n();
  const certs = useQuery(keyQueries.certificates());
  const date = useDate();
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<string>();
  const [done, setDone] = useState("");
  const remove = useKeysMutation(
    (alias: string) => certificates.remove(alias),
    (alias) => {
      setDone(t("keys.certs.removed", { alias }));
      setRemoving(undefined);
    },
  );
  const { reset: resetRemove } = remove;

  const columns = useMemo<ColumnDef<CertificateInfo, unknown>[]>(
    () => [
      { id: "alias", accessorKey: "certificateAlias", header: t("keys.col.alias"), cell: ({ row }) => <span className="font-medium">{row.original.certificateAlias}</span> },
      { id: "issuedTo", accessorFn: (c) => c.issuedTo ?? "", header: t("keys.col.issuedTo"), cell: ({ row }) => row.original.issuedTo || "–" },
      { id: "issuedBy", accessorFn: (c) => c.issuedBy ?? "", header: t("keys.col.issuedBy"), cell: ({ row }) => row.original.issuedBy || "–" },
      { id: "issuedOn", accessorFn: (c) => c.issuedOn ?? "", header: t("keys.col.issuedOn"), cell: ({ row }) => date(row.original.issuedOn) },
      { id: "validUntil", accessorFn: (c) => c.validUntil ?? "", header: t("keys.col.validUntil"), cell: ({ row }) => <ExpiryCell until={row.original.validUntil} /> },
      {
        id: "fingerprint",
        accessorFn: (c) => c.fingerprint ?? "",
        header: t("keys.col.fingerprint"),
        enableSorting: false,
        cell: ({ row }) => <code className="break-all text-xs">{row.original.fingerprint || "–"}</code>,
      },
      {
        id: "actions",
        header: t("keys.col.actions"),
        enableSorting: false,
        meta: { align: "right" },
        cell: ({ row }) => (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label={t("keys.remove.label", { name: row.original.certificateAlias })}
            onClick={() => {
              resetRemove();
              setRemoving(row.original.certificateAlias);
            }}
          >
            <Trash2 aria-hidden="true" />
            {t("keys.remove")}
          </Button>
        ),
      },
    ],
    [t, date, resetRemove],
  );

  const addButton = (
    <Button type="button" onClick={() => setAdding(true)}>
      <Plus aria-hidden="true" />
      {t("keys.certs.add")}
    </Button>
  );

  let body;
  if (certs.isPending) body = <Loading />;
  else if (certs.isError) body = <ErrorState error={certs.error} onRetry={() => void certs.refetch()} />;
  else if (certs.data.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("keys.certs.empty")}</EmptyTitle>
          <EmptyDescription>{t("keys.certs.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{addButton}</EmptyContent>
      </Empty>
    );
  else
    body = (
      <DataTable columns={columns} data={[...certs.data].sort((a, b) => a.certificateAlias.localeCompare(b.certificateAlias))} getRowId={(c) => c.certificateAlias} />
    );

  return (
    <section aria-label={t("keys.tab.certificates")} className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm text-muted-foreground">{t("keys.certs.intro")}</p>
        {certs.isSuccess && certs.data.length > 0 ? addButton : null}
      </div>
      <StatusLine text={done} />
      {body}
      {adding ? (
        <AddCertificateDialog
          taken={(certs.data ?? []).map((c) => c.certificateAlias)}
          onClose={() => setAdding(false)}
          onSaved={(alias) => {
            setDone(t("keys.certs.added", { alias }));
            setAdding(false);
          }}
        />
      ) : null}
      <ConfirmRemove target={removing} title={t("keys.certs.remove.title", { alias: removing ?? "" })} description={t("keys.certs.remove.description")} mutation={remove} onClose={() => setRemoving(undefined)} />
    </section>
  );
}

function AddCertificateDialog({ taken, onClose, onSaved }: { taken: string[]; onClose: () => void; onSaved: (alias: string) => void }) {
  const { t } = useI18n();
  const id = useId();
  const [alias, setAlias] = useState("");
  const [pem, setPem] = useState("");
  const [tried, setTried] = useState(false);
  const aliasProblem = nameProblem(alias, taken);
  const pemProblem = certificateProblem(pem);
  const save = useKeysMutation((v: { alias: string; pem: string }) => certificates.add(v.alias, v.pem), (v) => onSaved(v.alias));
  const a = aliasProblem === "required" && !tried ? undefined : aliasProblem;
  const p = pemProblem === "required" && !tried ? undefined : pemProblem;
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
        <form
          noValidate
          aria-label={t("keys.certs.add")}
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            setTried(true);
            if (!aliasProblem && !pemProblem && !save.isPending) save.mutate({ alias: alias.trim(), pem: pem.trim() });
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("keys.certs.add")}</DialogTitle>
            <DialogDescription>{t("keys.certs.dialog.hint")}</DialogDescription>
          </DialogHeader>
          <TextField id={`${id}-alias`} label={t("keys.field.alias")} value={alias} onChange={setAlias} error={a ? t(NAME_KEYS[a]) : undefined} autoComplete="off" />
          <MaterialField
            id={`${id}-pem`}
            label={t("keys.field.pem")}
            value={pem}
            onChange={setPem}
            hint={t("keys.certs.pem.hint")}
            placeholder="-----BEGIN CERTIFICATE-----"
            error={p ? t(CERT_KEYS[p]) : undefined}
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
              {save.isPending ? t("settings.saving") : t("keys.certs.save")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
