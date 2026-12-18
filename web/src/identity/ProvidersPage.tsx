import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { KeyRound, Pencil, Plus, Trash2 } from "lucide-react";
import { Button } from "@indentia/ui/primitives/button";
import { Input } from "@indentia/ui/primitives/input";
import { Dialog, DialogTitle, DialogDescription, DialogContent } from "@indentia/ui/primitives/dialog";
import { PageHeading } from "@indentia/ui/ops/shell";
import { type Provider, identity } from "../api/identity";
import { buildUrl } from "../api";
import { useI18n } from "../i18n/i18n";
import { CopyButton } from "../components/CopyButton";
import { ErrorState, Loading } from "../components/State";
import { SignInPageSection } from "./SignInPageSection";

const key = ["admin", "oidc"] as const;
const presets = {
  oidc: "",
  zitadel: "https://auth.indentia.ai",
  keycloak: "https://sso.example.org/realms/engineering",
};
export function validIssuer(raw: string) {
  try {
    const url = new URL(raw);
    return (
      /^https:\/\//i.test(raw) &&
      !/[\s?#\\]/.test(raw) &&
      url.protocol === "https:" &&
      !url.search &&
      !url.hash &&
      !url.username &&
      !url.password &&
      !/\/\.well-known(?:\/|$)/.test(url.pathname)
    );
  } catch {
    return false;
  }
}
function callback(p?: Provider) {
  const override = p?.attribute_mapping?.redirect_uri;
  return typeof override === "string" && override
    ? override
    : new URL(buildUrl("/api/v1/auth/sso/oidc/callback"), window.location.origin).href;
}

export function ProvidersPage() {
  const { locale, t } = useI18n();
  const nl = locale === "nl";
  const client = useQueryClient();
  const providers = useQuery({ queryKey: key, queryFn: identity.list });
  const [dialog, setDialog] = useState<{
    action: "new" | "edit" | "remove" | "toggle" | "group";
    provider?: Provider;
  }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [preset, setPreset] = useState<keyof typeof presets>("oidc");
  const [isPublic, setPublic] = useState(false);
  const [issuer, setIssuer] = useState("");
  const [message, setMessage] = useState("");
  const row = dialog?.provider;
  const editing = dialog?.action === "new" || dialog?.action === "edit";
  const open = (action: NonNullable<typeof dialog>["action"], provider?: Provider) => {
    setError("");
    setMessage("");
    setDialog({ action, provider });
    setPreset("oidc");
    setPublic(false);
    setIssuer(provider?.issuer_url ?? "");
  };
  const submit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (busy) return;
    const form = new FormData(e.currentTarget);
    const get = (k: string) => String(form.get(k) ?? "").trim();
    setError("");
    setBusy(true);
    try {
      if (editing) {
        if (!validIssuer(issuer.trim()))
          return setError(
            nl
              ? "Gebruik de HTTPS-issuer zonder discoverypad, query of fragment."
              : "Enter an HTTPS issuer without discovery path, query or fragment.",
          );
        const scopes = [...new Set(["openid", ...get("scopes").split(/[ ,]+/).filter(Boolean)])];
        const secret = String(form.get("secret") ?? "");
        if (!get("name") || !get("client") || (!isPublic && !secret.trim() && !row))
          return setError(nl ? "Vul de verplichte velden in." : "Fill in the required fields.");
        if (row && (row.issuer_url !== issuer.trim() || row.client_id !== get("client")) && !isPublic && !secret.trim())
          return setError(
            nl
              ? "Voer een nieuw geheim in of kies een publieke client."
              : "Enter a new secret or select a public client when changing the issuer or client ID.",
          );
        if (!isPublic && !form.has("pkce") && !secret.trim())
          return setError(
            nl ? "Voer het clientgeheim in om PKCE uit te schakelen." : "Enter the client secret to disable PKCE.",
          );
        const mapping = Object.fromEntries(
          ["username_claim", "email_claim", "groups_claim"]
            .filter((k) => get(k) || row?.attribute_mapping?.[k])
            .map((k) => [k, get(k) || null]),
        );
        const body = {
          name: get("name"),
          issuer_url: issuer.trim(),
          client_id: get("client"),
          ...(isPublic ? { client_secret: "" } : secret.trim() ? { client_secret: secret } : {}),
          scopes,
          pkce_enabled: isPublic || form.has("pkce"),
          auto_create_users: form.has("provision"),
          is_enabled: row?.is_enabled ?? false,
          map_groups_to_groups: form.has("groups"),
          attribute_mapping: mapping,
        };
        if (row) await identity.update(row.id, body);
        else await identity.create(body);
      } else if (row) {
        if (dialog?.action === "group") {
          if (!get("group")) return setError(nl ? "Vul de groepsnaam in." : "Enter a group name.");
          const group = await identity.provisionGroup(row.id, get("group"));
          await client.invalidateQueries({ queryKey: ["groups"] });
          setMessage((nl ? "Groep beschikbaar" : "Group ready") + " · " + group.name);
          setDialog(undefined);
          return;
        } else if (dialog?.action === "remove") await identity.remove(row.id);
        else await identity.toggle(row.id, !row.is_enabled);
      }
      setDialog(undefined);
      setMessage(
        dialog?.action === "new"
          ? nl
            ? "Provider opgeslagen. Registreer de callback en schakel de provider in."
            : "Provider saved. Register the callback and enable the provider."
          : nl
            ? "Wijzigingen opgeslagen."
            : "Changes saved.",
      );
      await Promise.all([
        client.invalidateQueries({ queryKey: key }),
        client.invalidateQueries({ queryKey: ["sso-providers"] }),
      ]);
    } catch {
      // Never echo a provider response that could include credentials.
      setError(
        nl
          ? "Opslaan mislukt. Controleer de instellingen en je beheerrechten."
          : "Request failed. Check your settings and administrator permissions.",
      );
    } finally {
      setBusy(false);
    }
  };
  const add = nl ? "Provider toevoegen" : "Add provider";
  const edit = nl ? "Provider bewerken" : "Edit provider";
  const remove = nl ? "Verwijderen" : "Delete";
  const toggle = (p: Provider) => (p.is_enabled ? (nl ? "Uitschakelen" : "Disable") : nl ? "Inschakelen" : "Enable");
  const groupLabel = nl ? "Groep voorbereiden" : "Provision group";
  const title =
    dialog?.action === "group"
      ? groupLabel
      : editing
        ? row
          ? edit
          : add
        : dialog?.action === "remove"
          ? remove
          : row
            ? toggle(row)
            : "";
  return (
    <section className="ar-stack">
      <PageHeading
        title={t("nav.oidc")}
        description={
          nl
            ? "Beheer aanmelding met OpenID Connect voor deze instantie."
            : "Manage OpenID Connect sign-in for this instance."
        }
      />
      <div className="ar-line">
        <h2>OpenID Connect</h2>
        <Button onClick={() => open("new")} disabled={!providers.isSuccess}>
          <Plus />
          {add}
        </Button>
      </div>
      <div className="ar-box ar-pad">
        <strong>Redirect URI</strong>
        <div className="ar-line">
          <code className="break-all">{callback()}</code>
          <CopyButton text={callback()} label={nl ? "URI kopiëren" : "Copy URI"} />
        </div>
        <p>
          {nl
            ? "Controleer het publieke backendadres bij gebruik van een proxy. Houd lokale toegang beschikbaar totdat je de aanmelding hebt getest."
            : "Verify the public backend address behind a proxy. Keep local access until a login succeeds."}
        </p>
      </div>
      {providers.isSuccess && <SignInPageSection providers={providers.data} />}
      {message && <p role="status">{message}</p>}
      {providers.isError ? (
        <ErrorState error={providers.error} onRetry={() => providers.refetch()} />
      ) : providers.isPending ? (
        <Loading />
      ) : providers.data.length === 0 ? (
        <div className="ar-blank">
          <KeyRound />
          <h2>{nl ? "Geen providers" : "No providers configured"}</h2>
          <p>
            {nl
              ? "Voeg ZITADEL, Keycloak of een andere OIDC-provider toe."
              : "Add ZITADEL, Keycloak or another OIDC provider."}
          </p>
        </div>
      ) : (
        providers.data.map((p) => (
          <article className="ar-box ar-pad" key={p.id}>
            <div className="ar-line">
              <h2>{p.name}</h2>
              <span className={p.is_enabled ? "ar-good" : ""}>
                {p.is_enabled ? (nl ? "Actief" : "Enabled") : nl ? "Uitgeschakeld" : "Disabled"}
              </span>
            </div>
            <code className="break-all">{p.issuer_url}</code>
            <p>
              Client ID · {p.client_id} / {p.scopes.join(" · ")}
            </p>
            {callback(p) !== callback() && <p className="break-all">Redirect URI · {callback(p)}</p>}
            <div className="flex flex-wrap gap-2">
              <Button variant="outline" onClick={() => open("edit", p)}>
                <Pencil />
                {edit}
              </Button>
              <Button variant="outline" onClick={() => open("toggle", p)}>
                {toggle(p)}
              </Button>
              {p.map_groups_to_groups && (
                <Button variant="outline" onClick={() => open("group", p)}>
                  {groupLabel}
                </Button>
              )}
              <Button variant="ghost" onClick={() => open("remove", p)}>
                <Trash2 />
                {remove}
              </Button>
            </div>
          </article>
        ))
      )}
      <Dialog
        open={!!dialog}
        onOpenChange={(v) => {
          if (!v && !busy) setDialog(undefined);
        }}
      >
        <DialogContent className="max-h-[90dvh] overflow-y-auto sm:max-w-xl">
          <DialogTitle>
            {title}
            {row ? " · " + row.name : ""}
          </DialogTitle>
          <DialogDescription>
            {dialog?.action === "group"
              ? nl
                ? "Gebruik de exacte groepsclaim. Lidmaatschappen volgen bij het inloggen."
                : "Match the group claim exactly. Membership syncs at sign-in."
              : editing
                ? nl
                  ? "Nieuwe providers starten uitgeschakeld."
                  : "New providers start disabled."
                : nl
                  ? "Deze wijziging beïnvloedt de aanmelding van gebruikers op de hele instantie."
                  : "This changes sign-in availability across the entire instance."}
          </DialogDescription>
          <form className="ar-form" onSubmit={submit}>
            {dialog?.action === "group" && (
              <label>
                {nl ? "Groepsnaam" : "Group name"}
                <Input name="group" required />
              </label>
            )}
            {editing && (
              <>
                {import.meta.env.VITE_MOCK === "1" && (
                  <p role="note">
                    {nl
                      ? "Testmodus. Gebruik alleen fictieve gegevens."
                      : "Demo mode. Use fictitious credentials only."}
                  </p>
                )}
                {!row && (
                  <label>
                    {nl ? "Sjabloon" : "Template"}
                    <select
                      value={preset}
                      onChange={(e) => {
                        const k = e.target.value as keyof typeof presets;
                        setPreset(k);
                        setIssuer(k === "keycloak" ? "" : presets[k]);
                      }}
                    >
                      <option value="oidc">OpenID Connect</option>
                      <option value="zitadel">ZITADEL</option>
                      <option value="keycloak">Keycloak</option>
                    </select>
                  </label>
                )}
                <label>
                  {nl ? "Weergavenaam" : "Display name"}
                  <Input name="name" required defaultValue={row?.name} placeholder="SSO" />
                </label>
                <label>
                  Issuer URL
                  <Input
                    name="issuer"
                    type="url"
                    required
                    value={issuer}
                    onChange={(e) => setIssuer(e.target.value)}
                    placeholder={presets[preset] || "https://sso.example.org"}
                  />
                </label>
                <label>
                  Client ID
                  <Input name="client" required defaultValue={row?.client_id} autoComplete="off" />
                </label>
                <label>
                  <input type="checkbox" checked={isPublic} onChange={(e) => setPublic(e.target.checked)} />{" "}
                  {row
                    ? nl
                      ? "Overschakelen op publieke client met PKCE"
                      : "Switch to a public client with PKCE"
                    : nl
                      ? "Publieke client met PKCE"
                      : "Public client with PKCE"}
                </label>
                {isPublic ? (
                  row && (
                    <p role="note">
                      {nl
                        ? "Opslaan verwijdert het bestaande clientgeheim."
                        : "Saving clears any existing client secret."}
                    </p>
                  )
                ) : (
                  <label>
                    Client secret
                    <Input
                      name="secret"
                      type="password"
                      autoComplete="new-password"
                      required={!row}
                      placeholder={
                        row ? (nl ? "Leeg laten om te behouden" : "Leave blank to keep current credentials") : ""
                      }
                    />
                  </label>
                )}
                <label>
                  Scopes
                  <Input name="scopes" defaultValue={row?.scopes.join(" ") ?? "openid profile email"} />
                </label>
                <label>
                  <input
                    type="checkbox"
                    name="pkce"
                    key={String(isPublic)}
                    disabled={isPublic}
                    defaultChecked={isPublic || (row?.pkce_enabled ?? true)}
                  />{" "}
                  PKCE (S256)
                </label>
                <label>
                  <input type="checkbox" name="provision" defaultChecked={row?.auto_create_users} />{" "}
                  {nl ? "Gebruikers automatisch aanmaken" : "Create users on first sign-in"}
                </label>
                <details>
                  <summary>{nl ? "Claims en groepen" : "Claims and groups"}</summary>
                  {Object.entries({
                    username_claim: "preferred_username",
                    email_claim: "email",
                    groups_claim: "groups",
                  }).map(([field, value]) => (
                    <label key={field}>
                      {field}
                      <Input
                        name={field}
                        placeholder={value}
                        defaultValue={String(row?.attribute_mapping?.[field] ?? "")}
                      />
                    </label>
                  ))}
                  <label>
                    <input type="checkbox" name="groups" defaultChecked={row?.map_groups_to_groups} />{" "}
                    {nl ? "Groepslidmaatschappen synchroniseren" : "Synchronize group memberships"}
                  </label>
                </details>
              </>
            )}
            {error && <p role="alert">{error}</p>}
            <div className="flex justify-end gap-2">
              <Button disabled={busy} type="button" variant="outline" onClick={() => setDialog(undefined)}>
                {nl ? "Annuleren" : "Cancel"}
              </Button>
              <Button disabled={busy} variant={dialog?.action === "remove" ? "destructive" : "default"} type="submit">
                {busy ? "…" : editing ? (nl ? "Opslaan" : "Save") : title}
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>
    </section>
  );
}
