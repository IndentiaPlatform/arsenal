/**
 * `/auth/callback`: exchanges the one-time OIDC/SAML callback `?code=` for a
 * session via `POST /api/v1/auth/sso/exchange`, seamlessly handling TOTP
 * challenge or forced enrollment when required.
 */
import { useMutation } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { BrandLogo } from "@indentia/ui";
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
  const next = safeNext(params.get("next"));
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
    if (!code || started.current) return;
    started.current = true;
    exchange.mutate(code);
  }, [code, exchange]);

  return (
    <main className="flex min-h-screen items-center justify-center bg-muted/40 p-6">
      <Card className="w-full max-w-sm">
        <CardHeader>
          <div className="mb-2">
            <BrandLogo />
          </div>
          <CardTitle>
            <h1 className="text-xl">Signing in with SSO</h1>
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
                <AlertTitle>SSO sign-in failed</AlertTitle>
                <AlertDescription>
                  {errorParam || (exchange.isError ? exchange.error.message : "Missing SSO exchange code.")}
                </AlertDescription>
              </Alert>
              <Button asChild variant="outline">
                <Link to="/login?local=1">Back to sign-in</Link>
              </Button>
            </>
          ) : (
            <div role="status" className="flex items-center gap-3 text-sm text-muted-foreground">
              <Spinner role="presentation" aria-hidden="true" aria-label={undefined} />
              Completing Indentia SSO sign-in…
            </div>
          )}
        </CardContent>
      </Card>
    </main>
  );
}
