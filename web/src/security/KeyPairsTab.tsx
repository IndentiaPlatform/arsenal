/**
 * Key pairs tab of `/admin/security/keys` (task 9.4): GPG and RSA pairs used
 * to sign repository metadata and release bundles. New pair (with Verify
 * before it is stored), assign to a repository, confirmed delete.
 */
import { useQuery } from "@tanstack/react-query";
import type { ColumnDef } from "@tanstack/react-table";
import { Link2, Plus, Trash2 } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { DataTable } from "@indentia/ui/ops/data";
import { StatusBadge } from "@indentia/ui/ops/kpi";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Field, FieldLabel } from "@indentia/ui/primitives/field";
import { NativeSelect, NativeSelectOption } from "@indentia/ui/primitives/native-select";
import { keyPairs, type KeyPair } from "../api";
import { ErrorState, Loading } from "../components/State";
import { served } from "../api/served";
import { useI18n } from "../i18n/i18n";
import type { MessageKey } from "../i18n/messages";
import { TextField } from "../repositories/fields";
import { message, StatusLine } from "../settings/shared";
import { hasProblems, pairBody, pairDraft, pairProblems, repoKeyProblem, type NameProblem, type PairDraft, type PairProblems } from "./keysModel";
import { ConfirmRemove, keyQueries, MaterialField, useKeysMutation } from "./keysShared";

export const NAME_KEYS: Record<NameProblem, MessageKey> = {
  required: "keys.problem.required",
  invalid: "keys.problem.name",
  duplicate: "keys.problem.duplicate",
};

/** Assigning a pair to a repository (task 9.4); hidden on a server that does not route it. */
const canAssign = () => served("POST /artifactory/api/v2/repositories/:p/keyPairs");

export function KeyPairsTab() {
  const { t } = useI18n();
  const pairs = useQuery(keyQueries.pairs());
  const [creating, setCreating] = useState(false);
  const [assigning, setAssigning] = useState<string>();
  const [removing, setRemoving] = useState<string>();
  const [done, setDone] = useState("");
  const remove = useKeysMutation(
    (name: string) => keyPairs.remove(name),
    (name) => {
      setDone(t("keys.pairs.removed", { name }));
      setRemoving(undefined);
    },
  );
  const { reset: resetRemove } = remove;

  const columns = useMemo<ColumnDef<KeyPair, unknown>[]>(
    () => [
      { id: "pairName", accessorKey: "pairName", header: t("keys.col.name"), cell: ({ row }) => <span className="font-medium">{row.original.pairName}</span> },
      {
        id: "pairType",
        accessorFn: (k) => k.pairType ?? "",
        header: t("keys.col.type"),
        cell: ({ row }) => (row.original.pairType ? <StatusBadge variant="info">{row.original.pairType}</StatusBadge> : "–"),
      },
      { id: "alias", accessorFn: (k) => k.alias ?? "", header: t("keys.col.alias"), cell: ({ row }) => row.original.alias || "–" },
      {
        id: "actions",
        header: t("keys.col.actions"),
        enableSorting: false,
        meta: { align: "right" },
        cell: ({ row }) => (
          <div className="flex justify-end gap-1">
            {canAssign() ? (
              <Button type="button" variant="ghost" size="sm" aria-label={t("keys.pairs.assign.label", { name: row.original.pairName })} onClick={() => setAssigning(row.original.pairName)}>
                <Link2 aria-hidden="true" />
                {t("keys.pairs.assign")}
              </Button>
            ) : null}
            <Button
              type="button"
              variant="ghost"
              size="sm"
              aria-label={t("keys.remove.label", { name: row.original.pairName })}
              onClick={() => {
                resetRemove();
                setRemoving(row.original.pairName);
              }}
            >
              <Trash2 aria-hidden="true" />
              {t("keys.remove")}
            </Button>
          </div>
        ),
      },
    ],
    [t, resetRemove],
  );

  const newButton = (
    <Button type="button" onClick={() => setCreating(true)}>
      <Plus aria-hidden="true" />
      {t("keys.pairs.new")}
    </Button>
  );

  let body;
  if (pairs.isPending) body = <Loading />;
  else if (pairs.isError) body = <ErrorState error={pairs.error} onRetry={() => void pairs.refetch()} />;
  else if (pairs.data.length === 0)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("keys.pairs.empty")}</EmptyTitle>
          <EmptyDescription>{t("keys.pairs.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{newButton}</EmptyContent>
      </Empty>
    );
  else body = <DataTable columns={columns} data={[...pairs.data].sort((a, b) => a.pairName.localeCompare(b.pairName))} getRowId={(k) => k.pairName} />;

  return (
    <section aria-label={t("keys.tab.pairs")} className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm text-muted-foreground">{t("keys.pairs.intro")}</p>
        {pairs.isSuccess && pairs.data.length > 0 ? newButton : null}
      </div>
      <StatusLine text={done} />
      {body}
      {creating ? (
        <NewPairDialog
          existing={pairs.data ?? []}
          onClose={() => setCreating(false)}
          onSaved={(name) => {
            setDone(t("keys.pairs.created", { name }));
            setCreating(false);
          }}
        />
      ) : null}
      {assigning ? (
        <AssignDialog
          pairName={assigning}
          onClose={() => setAssigning(undefined)}
          onSaved={(repo) => {
            setDone(t("keys.pairs.assigned", { name: assigning, repo }));
            setAssigning(undefined);
          }}
        />
      ) : null}
      <ConfirmRemove target={removing} title={t("keys.pairs.remove.title", { name: removing ?? "" })} description={t("keys.pairs.remove.description")} mutation={remove} onClose={() => setRemoving(undefined)} />
    </section>
  );
}

function NewPairDialog({ existing, onClose, onSaved }: { existing: KeyPair[]; onClose: () => void; onSaved: (name: string) => void }) {
  const { t } = useI18n();
  const id = useId();
  const [draft, setDraft] = useState<PairDraft>(pairDraft);
  const [tried, setTried] = useState(false);
  const [verified, setVerified] = useState(false);
  const problems = pairProblems(draft, existing);
  const save = useKeysMutation((d: PairDraft) => keyPairs.create(pairBody(d)), (d) => onSaved(d.pairName.trim()));
  const verify = useKeysMutation((d: PairDraft) => keyPairs.verify(pairBody(d)), () => setVerified(true));
  // A verification holds for the material it checked: any edit clears it.
  const set = (patch: Partial<PairDraft>) => {
    setDraft((d) => ({ ...d, ...patch }));
    setVerified(false);
    verify.reset();
  };
  const gpg = draft.pairType === "GPG";

  const err = (f: keyof PairProblems): string | undefined => {
    const p = problems[f];
    if (!p || (p === "required" && !tried)) return undefined;
    if (f === "pairName" || f === "alias") return t(NAME_KEYS[p as NameProblem]);
    if (p === "required") return t("keys.problem.required");
    if (f === "publicKey") return t(gpg ? "keys.problem.pgpPublic" : "keys.problem.pemPublic");
    return t(gpg ? "keys.problem.pgpPrivate" : "keys.problem.pemPrivate");
  };

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
        <form
          noValidate
          aria-label={t("keys.pairs.dialog")}
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            setTried(true);
            if (!hasProblems(problems) && !save.isPending) save.mutate(draft);
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("keys.pairs.dialog")}</DialogTitle>
            <DialogDescription>{t("keys.pairs.dialog.hint")}</DialogDescription>
          </DialogHeader>
          <div className="grid gap-4 sm:grid-cols-[1fr_1fr_8rem]">
            <TextField id={`${id}-name`} label={t("keys.field.pairName")} value={draft.pairName} onChange={(pairName) => set({ pairName })} error={err("pairName")} autoComplete="off" />
            <TextField id={`${id}-alias`} label={t("keys.field.alias")} value={draft.alias} onChange={(alias) => set({ alias })} error={err("alias")} autoComplete="off" />
            <Field>
              <FieldLabel htmlFor={`${id}-type`}>{t("keys.field.pairType")}</FieldLabel>
              <NativeSelect id={`${id}-type`} value={draft.pairType} onChange={(e) => set({ pairType: e.target.value as PairDraft["pairType"] })}>
                <NativeSelectOption value="GPG">GPG</NativeSelectOption>
                <NativeSelectOption value="RSA">RSA</NativeSelectOption>
              </NativeSelect>
            </Field>
          </div>
          <MaterialField
            id={`${id}-public`}
            label={t("keys.field.publicKey")}
            value={draft.publicKey}
            onChange={(publicKey) => set({ publicKey })}
            placeholder={gpg ? "-----BEGIN PGP PUBLIC KEY BLOCK-----" : "-----BEGIN PUBLIC KEY-----"}
            error={err("publicKey")}
          />
          <MaterialField
            id={`${id}-private`}
            label={t("keys.field.privateKey")}
            value={draft.privateKey}
            onChange={(privateKey) => set({ privateKey })}
            placeholder={gpg ? "-----BEGIN PGP PRIVATE KEY BLOCK-----" : "-----BEGIN PRIVATE KEY-----"}
            hint={t("keys.field.privateKey.hint")}
            error={err("privateKey")}
          />
          <TextField
            id={`${id}-pass`}
            type="password"
            label={t("keys.field.passphrase")}
            value={draft.passphrase}
            onChange={(passphrase) => set({ passphrase })}
            autoComplete="new-password"
            hint={t("keys.field.passphrase.optional")}
          />
          <div aria-live="polite">
            {verified ? (
              <Alert role="note">
                <AlertDescription>{t("keys.pairs.verified")}</AlertDescription>
              </Alert>
            ) : null}
          </div>
          {verify.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{t("keys.pairs.verifyFailed", { error: message(verify.error) })}</AlertDescription>
            </Alert>
          ) : null}
          {save.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>{message(save.error)}</AlertDescription>
            </Alert>
          ) : null}
          {tried && hasProblems(problems) ? (
            <p role="alert" className="text-sm text-destructive">
              {t("settings.fixErrors")}
            </p>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            {served("POST /artifactory/api/security/keypair/verify") ? (
              <Button
                type="button"
                variant="outline"
                disabled={verify.isPending}
                onClick={() => {
                  setTried(true);
                  if (!hasProblems(problems) && !verify.isPending) verify.mutate(draft);
                }}
              >
                {verify.isPending ? t("keys.pairs.verifying") : t("keys.pairs.verify")}
              </Button>
            ) : null}
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("settings.saving") : t("keys.pairs.create")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function AssignDialog({ pairName, onClose, onSaved }: { pairName: string; onClose: () => void; onSaved: (repo: string) => void }) {
  const { t } = useI18n();
  const id = useId();
  const [repo, setRepo] = useState("");
  const [tried, setTried] = useState(false);
  const problem = repoKeyProblem(repo);
  const save = useKeysMutation((r: string) => keyPairs.assign(r, pairName), (r) => onSaved(r));
  const shown = problem === "required" && !tried ? undefined : problem;
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="sm:max-w-lg">
        <form
          noValidate
          aria-label={t("keys.pairs.assign.title", { name: pairName })}
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            setTried(true);
            if (!problem && !save.isPending) save.mutate(repo.trim());
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("keys.pairs.assign.title", { name: pairName })}</DialogTitle>
            <DialogDescription>{t("keys.pairs.assign.hint")}</DialogDescription>
          </DialogHeader>
          <TextField
            id={`${id}-repo`}
            label={t("keys.field.repository")}
            value={repo}
            onChange={setRepo}
            autoComplete="off"
            error={shown ? t(shown === "required" ? "keys.problem.required" : "keys.problem.repo") : undefined}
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
              {save.isPending ? t("settings.saving") : t("keys.pairs.assign")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
