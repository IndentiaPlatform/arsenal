/**
 * `/auth/callback`: exchanges the one-time OIDC/SAML callback `?code=` for a
 * session via `POST /api/v1/auth/sso/exchange`, seamlessly handling TOTP
 * challenge or forced enrollment when required.
 */
import { useMutation } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { Brand, Attribution } from "../app/Brand";
import { useI18n } from "../i18n/i18n";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Spinner } from "@indentia/ui/primitives/spinner";
import { auth } from "../api";
import { safeNext } from "../session/next";
import { SecondFactorForm, TotpEnrollmentForm, useFinishSignIn } from "./LoginPage";

export function AuthCallbackPage() {
  const [params] = useSearchParams();
  const code = params.get("code");
  const errorParam = params.get("error");
  const nl = useI18n().locale === "nl";
  const [next] = useState(() => {
    try {
      return safeNext(params.get("next") ?? sessionStorage.getItem("arsenal.sso.next"));
    } catch {
      return safeNext(params.get("next"));
    }
  });
  const finish = useFinishSignIn(next);
  const started = useRef(false);
  const [totpState, setTotpState] = useState<{ token: string; mode: "verify" | "enroll" } | null>(null);

  const exchange = useMutation({
    mutationFn: auth.ssoExchange,
    onSuccess: async (res) => {
      if (res.totp_enrollment_required && res.totp_token) {
        setTotpState({ token: res.totp_token, mode: "enroll" });
        return;
      }
      if (res.totp_required && res.totp_token) {
        setTotpState({ token: res.totp_token, mode: "verify" });
        return;
      }
      await finish(res);
    },
  });

  useEffect(() => {
    if (started.current) return;
    try {
      sessionStorage.removeItem("arsenal.sso.next");
    } catch {
      /* storage disabled */
    }
    if (window.location.search) window.history.replaceState(window.history.state, "", window.location.pathname);
    if (!code || errorParam) return;
    started.current = true;
    exchange.mutate(code);
  }, [code, errorParam, exchange]);

  return (
    <main className="ar-login flex min-h-screen items-center justify-center bg-muted/40 p-6">
      <Card className="w-full max-w-sm">
        <CardHeader>
          <div className="mb-2">
            <Brand />
          </div>
          <CardTitle>
            <h1 className="text-xl">{nl ? "Inloggen met SSO" : "Signing in with SSO"}</h1>
          </CardTitle>
        </CardHeader>
        <CardContent className="flex flex-col gap-4">
          {totpState?.mode === "enroll" ? (
            <TotpEnrollmentForm totpToken={totpState.token} onSignedIn={finish} />
          ) : totpState?.mode === "verify" ? (
            <SecondFactorForm totpToken={totpState.token} onSignedIn={finish} />
          ) : errorParam || exchange.isError || !code ? (
            <>
              <Alert variant="destructive" role="alert">
                <AlertTitle>{nl ? "SSO-aanmelding mislukt" : "SSO sign-in failed"}</AlertTitle>
                <AlertDescription>
                  {errorParam
                    ? nl
                      ? "De provider heeft de aanmelding geweigerd."
                      : "The provider declined the sign-in."
                    : nl
                      ? "De aanmeldcode ontbreekt of is verlopen. Start een nieuwe aanmelding."
                      : "The sign-in code is missing or could not be exchanged. Start a new sign-in."}
                </AlertDescription>
              </Alert>
              <Button asChild variant="outline">
                <Link to="/login?local=1">{nl ? "Terug naar inloggen" : "Back to sign-in"}</Link>
              </Button>
            </>
          ) : (
            <div role="status" className="flex items-center gap-3 text-sm text-muted-foreground">
              <Spinner role="presentation" aria-hidden="true" aria-label={undefined} />
              {nl ? "Aanmelding afronden…" : "Completing sign-in…"}
            </div>
          )}
        </CardContent>
      </Card>
      <Attribution platform />
    </main>
  );
}
