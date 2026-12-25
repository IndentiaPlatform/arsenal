/**
 * `/admin/security/keys` (task 9.4): certificates and keys. An overview strip
 * of counts above four tabs (`?tab=`): the system GPG signing key, signing key
 * pairs, trusted public keys and client TLS certificates.
 */
import { useQuery } from "@tanstack/react-query";
import { KeyRound, Upload } from "lucide-react";
import { useId, useState } from "react";
import { useSearchParams } from "react-router";
import { CodeBlock } from "@indentia/ui/ops/agentic";
import { FormSectionCard } from "@indentia/ui/ops/forms";
import { KpiStrip } from "@indentia/ui/ops/kpi";
import { PageHeading } from "@indentia/ui/ops/shell";
import { Alert, AlertDescription } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@indentia/ui/primitives/dialog";
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle } from "@indentia/ui/primitives/empty";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@indentia/ui/primitives/tabs";
import { gpgKey } from "../api";
import { ErrorState, Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";
import { TextField } from "../repositories/fields";
import { message, StatusLine } from "../settings/shared";
import { CertificatesTab } from "./CertificatesTab";
import { KeyPairsTab } from "./KeyPairsTab";
import { expiryOf, keysTab, materialProblem, PGP_PRIVATE, PGP_PUBLIC } from "./keysModel";
import { keyQueries, MaterialField, useKeysMutation } from "./keysShared";
import { TrustedKeysTab } from "./TrustedKeysTab";
import { served, servedAll } from "../api/served";

/** The system GPG key calls; the signing tab is offered only when this server routes them. */
const gpgServed = () =>
  servedAll(
    "GET /artifactory/api/gpg/key/public",
    "PUT /artifactory/api/gpg/key/public",
    "PUT /artifactory/api/gpg/key/private",
    "PUT /artifactory/api/gpg/passphrase",
  );

export function KeysPage() {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const signing = gpgServed();
  // Trusted keys only on a server that lists them.
  const trustedOn = served("GET /artifactory/api/security/keys/trusted");
  const asked = keysTab(params.get("tab"));
  const tab = (asked === "signing" && !signing) || (asked === "trusted" && !trustedOn) ? "pairs" : asked;
  const setTab = (next: string) =>
    setParams(
      (prev) => {
        const p = new URLSearchParams(prev);
        if (next === "signing") p.delete("tab");
        else p.set("tab", next);
        return p;
      },
      { replace: true },
    );

  const gpg = useQuery({ ...keyQueries.gpg(), enabled: signing });
  const pairs = useQuery(keyQueries.pairs());
  const trusted = useQuery({ ...keyQueries.trusted(), enabled: trustedOn });
  const certs = useQuery(keyQueries.certificates());
  const count = (q: { isSuccess: boolean; data?: unknown[] }) => (q.isSuccess ? String(q.data?.length ?? 0) : "–");
  const now = new Date();
  const expiring = certs.data?.filter((c) => expiryOf(c.validUntil, now) !== "valid" && expiryOf(c.validUntil, now) !== "unknown").length ?? 0;

  return (
    <section className="flex flex-col gap-6">
      <PageHeading title={t("keys.title")} description={t("keys.description")} />
      <nav aria-label={t("keys.overview")}>
        <KpiStrip
          className="rounded-md border"
          onMetricClick={setTab}
          metrics={[
            ...(signing
              ? [{ id: "signing", label: t("keys.tab.signing"), value: gpg.isSuccess ? t(gpg.data ? "keys.signing.set" : "keys.signing.notSet") : "–" }]
              : []),
            { id: "pairs", label: t("keys.tab.pairs"), value: count(pairs) },
            ...(trustedOn ? [{ id: "trusted", label: t("keys.tab.trusted"), value: count(trusted) }] : []),
            {
              id: "certificates",
              label: t("keys.tab.certificates"),
              value: count(certs),
              subtitle: expiring ? t("keys.certs.expiring", { count: expiring }) : undefined,
            },
          ]}
        />
      </nav>
      <Tabs value={tab} onValueChange={setTab}>
        <TabsList variant="line" aria-label={t("keys.tabs")}>
          {signing ? <TabsTrigger value="signing">{t("keys.tab.signing")}</TabsTrigger> : null}
          <TabsTrigger value="pairs">{t("keys.tab.pairs")}</TabsTrigger>
          {trustedOn ? <TabsTrigger value="trusted">{t("keys.tab.trusted")}</TabsTrigger> : null}
          <TabsTrigger value="certificates">{t("keys.tab.certificates")}</TabsTrigger>
        </TabsList>
        {signing ? (
          <TabsContent value="signing" className="pt-4">
            <SigningKeyTab />
          </TabsContent>
        ) : null}
        <TabsContent value="pairs" className="pt-4">
          <KeyPairsTab />
        </TabsContent>
        {trustedOn ? (
          <TabsContent value="trusted" className="pt-4">
            <TrustedKeysTab />
          </TabsContent>
        ) : null}
        <TabsContent value="certificates" className="pt-4">
          <CertificatesTab />
        </TabsContent>
      </Tabs>
    </section>
  );
}

type SigningDialog = "public" | "private" | "passphrase";

/** The system GPG key signing Debian, RPM and Alpine metadata. */
function SigningKeyTab() {
  const { t } = useI18n();
  const gpg = useQuery(keyQueries.gpg());
  const [dialog, setDialog] = useState<SigningDialog>();
  const [done, setDone] = useState("");

  const actions = (
    <div className="flex flex-wrap gap-2">
      <Button type="button" onClick={() => setDialog("public")}>
        <Upload aria-hidden="true" />
        {t("keys.signing.uploadPublic")}
      </Button>
      <Button type="button" variant="outline" onClick={() => setDialog("private")}>
        <Upload aria-hidden="true" />
        {t("keys.signing.uploadPrivate")}
      </Button>
      <Button type="button" variant="outline" onClick={() => setDialog("passphrase")}>
        <KeyRound aria-hidden="true" />
        {t("keys.signing.passphrase")}
      </Button>
    </div>
  );

  let body;
  if (gpg.isPending) body = <Loading />;
  else if (gpg.isError) body = <ErrorState error={gpg.error} onRetry={() => void gpg.refetch()} />;
  else if (!gpg.data)
    body = (
      <Empty className="border">
        <EmptyHeader>
          <EmptyTitle>{t("keys.signing.empty")}</EmptyTitle>
          <EmptyDescription>{t("keys.signing.empty.hint")}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>{actions}</EmptyContent>
      </Empty>
    );
  else
    body = (
      <FormSectionCard title={t("keys.signing.public")} description={t("keys.signing.public.hint")} learnMore={actions}>
        <CodeBlock code={gpg.data.trim()} language="text" />
      </FormSectionCard>
    );

  return (
    <section aria-label={t("keys.tab.signing")} className="flex flex-col gap-3">
      <p className="text-sm text-muted-foreground">{t("keys.signing.intro")}</p>
      <StatusLine text={done} />
      {body}
      {dialog ? (
        <SigningKeyDialog
          kind={dialog}
          onClose={() => setDialog(undefined)}
          onSaved={(text) => {
            setDone(text);
            setDialog(undefined);
          }}
        />
      ) : null}
    </section>
  );
}

const SIGNING_SAVE = {
  public: (v: string) => gpgKey.setPublic(v.trim()),
  private: (v: string) => gpgKey.setPrivate(v.trim()),
  passphrase: (v: string) => gpgKey.setPassphrase(v),
} as const;

function SigningKeyDialog({ kind, onClose, onSaved }: { kind: SigningDialog; onClose: () => void; onSaved: (text: string) => void }) {
  const { t } = useI18n();
  const id = useId();
  const [value, setValue] = useState("");
  const [tried, setTried] = useState(false);
  const save = useKeysMutation((v: string) => SIGNING_SAVE[kind](v), () => onSaved(t(`keys.signing.saved.${kind}`)));
  const problem = kind === "passphrase" ? undefined : materialProblem(value, [kind === "public" ? PGP_PUBLIC : PGP_PRIVATE]);
  const shown = problem === "required" && !tried ? undefined : problem;

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent closeLabel={t("common.close")} className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
        <form
          noValidate
          aria-label={t(`keys.signing.dialog.${kind}`)}
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            setTried(true);
            if (!problem && !save.isPending) save.mutate(value);
          }}
        >
          <DialogHeader>
            <DialogTitle>{t(`keys.signing.dialog.${kind}`)}</DialogTitle>
            <DialogDescription>{t(`keys.signing.dialog.${kind}.hint`)}</DialogDescription>
          </DialogHeader>
          {kind === "passphrase" ? (
            <TextField
              id={`${id}-pass`}
              type="password"
              label={t("keys.field.passphrase")}
              value={value}
              onChange={setValue}
              autoComplete="new-password"
              hint={t("keys.signing.passphrase.hint")}
            />
          ) : (
            <MaterialField
              id={`${id}-key`}
              label={t(kind === "public" ? "keys.field.publicKey" : "keys.field.privateKey")}
              value={value}
              onChange={setValue}
              placeholder={kind === "public" ? "-----BEGIN PGP PUBLIC KEY BLOCK-----" : "-----BEGIN PGP PRIVATE KEY BLOCK-----"}
              error={shown ? t(shown === "required" ? "keys.problem.required" : kind === "public" ? "keys.problem.pgpPublic" : "keys.problem.pgpPrivate") : undefined}
            />
          )}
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
              {save.isPending ? t("settings.saving") : t("settings.save")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
