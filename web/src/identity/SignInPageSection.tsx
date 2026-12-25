import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Button } from "@indentia/ui/primitives/button";
import { identity, type Provider } from "../api/identity";
import type { LoginMode, LoginPageSettings } from "../api/types";
import { useI18n } from "../i18n/i18n";
import { CopyButton } from "../components/CopyButton";
import { ErrorState, Loading } from "../components/State";

const key = ["admin", "login-page"] as const;

/**
 * Admin setting for what `/login` shows once SSO is set up: the SSO buttons
 * with the local form, the SSO buttons only, or straight to the provider.
 * `/login?local` keeps the full page reachable for a local administrator.
 */
export function SignInPageSection({ providers }: { providers: Provider[] }) {
  const { locale } = useI18n();
  const nl = locale === "nl";
  const current = useQuery({ queryKey: key, queryFn: identity.loginPage });
  return (
    <section className="ar-box ar-pad" aria-labelledby="sign-in-page">
      <h2 id="sign-in-page">{nl ? "Inlogpagina" : "Sign-in page"}</h2>
      {current.isError ? (
        <ErrorState error={current.error} onRetry={() => current.refetch()} />
      ) : current.isPending ? (
        <Loading />
      ) : (
        <SignInPageForm initial={current.data} providers={providers} />
      )}
    </section>
  );
}

function SignInPageForm({ initial, providers }: { initial: LoginPageSettings; providers: Provider[] }) {
  const { locale } = useI18n();
  const nl = locale === "nl";
  const client = useQueryClient();
  const [mode, setMode] = useState<LoginMode>(initial.mode);
  const [provider, setProvider] = useState(initial.sso_provider ?? "");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");

  const enabled = providers.filter((p) => p.is_enabled);
  const local = new URL(import.meta.env.BASE_URL.replace(/\/$/, "") + "/login?local", window.location.origin).href;
  const modes: { value: LoginMode; label: string; hint: string }[] = [
    {
      value: "form",
      label: nl ? "SSO-knoppen en inlogformulier" : "SSO buttons and sign-in form",
      hint: nl
        ? "Gebruikers kiezen een SSO-provider of loggen in met een lokaal account."
        : "Users pick an SSO provider or sign in with a local account.",
    },
    {
      value: "sso",
      label: nl ? "Alleen SSO-knop" : "SSO button only",
      hint: nl ? "Het lokale inlogformulier is verborgen." : "The local sign-in form is hidden.",
    },
    {
      value: "sso_redirect",
      label: nl ? "Direct naar SSO" : "Straight to SSO",
      hint: nl
        ? "Geen inlogpagina: de browser gaat meteen naar de provider."
        : "No sign-in page: the browser goes straight to the provider.",
    },
  ];

  const submit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (busy) return;
    setBusy(true);
    setMessage("");
    setError("");
    try {
      const saved = await identity.saveLoginPage({ mode, sso_provider: provider || null });
      client.setQueryData(key, saved);
      await client.invalidateQueries({ queryKey: ["login-page"] });
      setMessage(nl ? "Inlogpagina opgeslagen." : "Sign-in page saved.");
    } catch {
      setError(
        nl
          ? "Opslaan mislukt. Controleer je beheerrechten."
          : "Saving failed. Check your administrator permissions.",
      );
    } finally {
      setBusy(false);
    }
  };

  return (
    <form className="ar-form" onSubmit={submit}>
      <fieldset className="flex flex-col gap-2">
        <legend className="sr-only">{nl ? "Inlogmodus" : "Sign-in mode"}</legend>
        {modes.map((m) => (
          <label key={m.value}>
            <input
              type="radio"
              name="login-mode"
              value={m.value}
              checked={mode === m.value}
              onChange={() => setMode(m.value)}
            />
            <span>
              {m.label}
              <span className="block text-sm text-muted-foreground">{m.hint}</span>
            </span>
          </label>
        ))}
      </fieldset>
      {mode === "sso_redirect" && (
        <label>
          {nl ? "Provider" : "Provider"}
          <select value={provider} onChange={(e) => setProvider(e.target.value)}>
            <option value="">
              {nl ? "Automatisch (de enige actieve provider)" : "Automatic (the only enabled provider)"}
            </option>
            {enabled.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {mode !== "form" && enabled.length === 0 && (
        <p role="note">
          {nl
            ? "Er is nog geen actieve provider. Tot je er een inschakelt, toont de inlogpagina het formulier."
            : "No provider is enabled yet. Until one is, the sign-in page shows the form."}
        </p>
      )}
      {mode === "sso_redirect" && !provider && enabled.length > 1 && (
        <p role="note">
          {nl
            ? "Kies een provider: met meerdere actieve providers toont de pagina anders de SSO-knoppen."
            : "Pick a provider: with several enabled, the page shows the SSO buttons instead."}
        </p>
      )}
      {mode !== "form" && (
        <div>
          <p>
            {nl
              ? "Lokaal inloggen blijft mogelijk via deze URL, bijvoorbeeld als de provider niet bereikbaar is:"
              : "Local sign-in stays available at this URL, for example when the provider is unreachable:"}
          </p>
          <div className="ar-line">
            <code className="break-all">{local}</code>
            <CopyButton text={local} label={nl ? "URL kopiëren" : "Copy URL"} />
          </div>
        </div>
      )}
      {message && <p role="status">{message}</p>}
      {error && <p role="alert">{error}</p>}
      <div className="flex justify-end">
        <Button type="submit" disabled={busy}>
          {busy ? "…" : nl ? "Opslaan" : "Save"}
        </Button>
      </div>
    </form>
  );
}
