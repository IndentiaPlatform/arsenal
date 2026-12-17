import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { Navigate, useNavigate, useSearchParams } from "react-router";
import { BrandLogo, ServiceUnavailableOverlay, useServiceHealth } from "@indentia/ui";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Field, FieldGroup, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Spinner } from "@indentia/ui/primitives/spinner";
import { ApiError, artifactoryPaths, auth, buildUrl, queries, type LoginResponse } from "../api";
import { useI18n } from "../i18n/i18n";
import { safeNext } from "../session/next";
import { recordTokens } from "../session/session";

/** "Remember me" keeps the username on this device for the next sign-in. */
export const REMEMBER_KEY = "arsenal.login.username";

function rememberedUsername(): string {
  try {
    return localStorage.getItem(REMEMBER_KEY) ?? "";
  } catch {
    return "";
  }
}

function storeRemembered(username: string, remember: boolean) {
  try {
    if (remember) localStorage.setItem(REMEMBER_KEY, username);
    else localStorage.removeItem(REMEMBER_KEY);
  } catch {
    /* storage unavailable */
  }
}

const pingOk = (_body: unknown, res: Response) => res.ok;

function ServiceHealth() {
  const { t } = useI18n();
  const health = useServiceHealth({ healthUrl: buildUrl(artifactoryPaths.ping), isHealthy: pingOk });
  return (
    <ServiceUnavailableOverlay
      open={health.down}
      title={t("login.unavailable.title")}
      description={t("login.unavailable.description")}
      retryLabel={t("common.retry")}
      retryingLabel={t("login.unavailable.retrying")}
      retrying={health.checking}
      onRetry={() => void health.retry()}
    />
  );
}

/**
 * The second sign-in factor: a password or gateway sign-in answered
 * `totp_required` with a pending `totp_token`; the code (or a backup code)
 * exchanges it for a session (`POST /api/v1/auth/totp/verify`).
 */
function SecondFactorForm({ totpToken, onSignedIn }: { totpToken: string; onSignedIn: (res: LoginResponse) => Promise<void> }) {
  const { t } = useI18n();
  const [code, setCode] = useState("");
  const verify = useMutation({
    mutationFn: auth.totpVerify,
    onSuccess: onSignedIn,
  });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    verify.mutate({ totp_token: totpToken, code: code.trim() });
  };
  return (
    <form onSubmit={submit} className="flex flex-col gap-4" noValidate aria-busy={verify.isPending}>
      <Alert role="status">
        <AlertTitle>{t("login.totp.title")}</AlertTitle>
        <AlertDescription>{t("login.totp.prompt")}</AlertDescription>
      </Alert>
      <Field>
        <FieldLabel htmlFor="totp-code">{t("login.totp.code")}</FieldLabel>
        <Input
          id="totp-code"
          autoComplete="one-time-code"
          inputMode="numeric"
          autoFocus
          value={code}
          onChange={(e) => setCode(e.target.value)}
          required
        />
      </Field>
      {verify.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertTitle>{t("login.failedTitle")}</AlertTitle>
          <AlertDescription>{t("login.failed", { message: verify.error.message })}</AlertDescription>
        </Alert>
      ) : null}
      <Button type="submit" disabled={verify.isPending || !code.trim()}>
        {verify.isPending ? <Spinner role="presentation" aria-hidden="true" aria-label={undefined} /> : null}
        {verify.isPending ? t("login.submitting") : t("login.totp.submit")}
      </Button>
    </form>
  );
}

/** Finish a sign-in: record the session and continue to `next`. */
function useFinishSignIn(next: string) {
  const navigate = useNavigate();
  const qc = useQueryClient();
  return async (res: LoginResponse | undefined) => {
    recordTokens(res?.expires_in);
    await qc.invalidateQueries({ queryKey: queries.keys.me });
    navigate(next, { replace: true });
  };
}

function LoginForm({ next }: { next: string }) {
  const { t } = useI18n();
  const finish = useFinishSignIn(next);
  const [username, setUsername] = useState(rememberedUsername);
  const [password, setPassword] = useState("");
  const [remember, setRemember] = useState(() => rememberedUsername() !== "");
  const [totpToken, setTotpToken] = useState<string | null>(null);

  const login = useMutation({
    mutationFn: auth.login,
    onSuccess: async (res) => {
      storeRemembered(username, remember);
      if (res?.totp_required && res.totp_token) {
        setTotpToken(res.totp_token);
        return;
      }
      await finish(res);
    },
  });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    login.mutate({ username, password });
  };

  if (totpToken) return <SecondFactorForm totpToken={totpToken} onSignedIn={finish} />;

  return (
    <form onSubmit={submit} className="flex flex-col gap-4" noValidate aria-busy={login.isPending}>
      <FieldGroup className="gap-4">
        <Field>
          <FieldLabel htmlFor="username">{t("login.username")}</FieldLabel>
          <Input
            id="username"
            autoComplete="username"
            autoFocus={!username}
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            required
          />
        </Field>
        <Field>
          <FieldLabel htmlFor="password">{t("login.password")}</FieldLabel>
          <Input
            id="password"
            type="password"
            autoComplete="current-password"
            autoFocus={!!username}
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            required
          />
        </Field>
        <Field orientation="horizontal">
          <Checkbox id="remember" checked={remember} onCheckedChange={(v) => setRemember(v === true)} />
          <FieldLabel htmlFor="remember" className="font-normal">
            {t("login.rememberMe")}
          </FieldLabel>
        </Field>
      </FieldGroup>
      {login.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertTitle>{t("login.failedTitle")}</AlertTitle>
          <AlertDescription>{t("login.failed", { message: login.error.message })}</AlertDescription>
        </Alert>
      ) : null}
      <Button type="submit" disabled={login.isPending || !username || !password}>
        {login.isPending ? <Spinner role="presentation" aria-hidden="true" aria-label={undefined} /> : null}
        {login.isPending ? t("login.submitting") : t("login.submit")}
      </Button>
    </form>
  );
}

/**
 * Behind the Indentia gateway the visitor is already signed in to their
 * Indentia account, so the page first asks the backend for a session for that
 * account (`POST /api/v1/auth/sso/gate`) and shows the password form only when
 * that is not possible. After signing out (`?signed_out=1`) or with `?local=1`
 * it waits for the button instead. A 404 means there is no gateway: then only
 * the form shows.
 */
function SignIn({ next, auto }: { next: string; auto: boolean }) {
  const { t } = useI18n();
  const finish = useFinishSignIn(next);
  const started = useRef(false);
  const gate = useMutation({
    mutationFn: auth.gate,
    onSuccess: async (res) => {
      if (res?.totp_required || !res?.access_token) return;
      await finish(res);
    },
  });
  const { mutate } = gate;
  useEffect(() => {
    if (!auto || started.current) return;
    started.current = true;
    mutate();
  }, [auto, mutate]);

  const signedIn = gate.isSuccess && !gate.data?.totp_required && Boolean(gate.data?.access_token);
  if (gate.isPending || (auto && gate.isIdle) || signedIn) {
    return (
      <div role="status" className="flex items-center gap-3 text-sm text-muted-foreground">
        <Spinner role="presentation" aria-hidden="true" aria-label={undefined} />
        {t("login.gate.signingIn")}
      </div>
    );
  }
  // A gate account has no password to fall back on: a second-factor answer
  // goes straight to the code form.
  if (gate.data?.totp_required && gate.data.totp_token) {
    return <SecondFactorForm totpToken={gate.data.totp_token} onSignedIn={finish} />;
  }
  const noGateway = gate.error instanceof ApiError && gate.error.status === 404;
  return (
    <div className="flex flex-col gap-4">
      {noGateway ? null : (
        <>
          <Button type="button" variant="outline" onClick={() => mutate()}>
            {t("login.gate.button")}
          </Button>
          {gate.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertTitle>{t("login.failedTitle")}</AlertTitle>
              <AlertDescription>{t("login.gate.failed", { message: gate.error.message })}</AlertDescription>
            </Alert>
          ) : null}
          <p className="text-center text-xs text-muted-foreground">{t("login.gate.or")}</p>
        </>
      )}
      <LoginForm next={next} />
    </div>
  );
}

/**
 * `/login`: sign in with the native auth endpoints, then continue to `?next=`.
 * While the existing session is being checked only the logo and a spinner
 * show; a signed-in visitor is sent straight on.
 */
export function LoginPage() {
  const { t } = useI18n();
  const [params] = useSearchParams();
  const next = safeNext(params.get("next"));
  const me = useQuery({ ...queries.me(), staleTime: 0 });

  if (me.isSuccess) return <Navigate to={next} replace />;

  return (
    <main className="relative flex min-h-screen items-center justify-center bg-muted/40 p-6">
      {me.isPending ? (
        <div className="flex flex-col items-center gap-6">
          <BrandLogo />
          <div role="status" aria-label={t("login.checking")}>
            <Spinner role="presentation" aria-hidden="true" aria-label={undefined} className="size-6" />
          </div>
        </div>
      ) : (
        <Card className="w-full max-w-sm">
          <CardHeader>
            <div className="mb-2">
              <BrandLogo />
            </div>
            <CardTitle>
              <h1 className="text-xl">{t("login.title")}</h1>
            </CardTitle>
            <CardDescription>{t("login.subtitle")}</CardDescription>
          </CardHeader>
          <CardContent>
            <SignIn next={next} auto={!params.has("signed_out") && !params.has("local")} />
          </CardContent>
        </Card>
      )}
      <ServiceHealth />
    </main>
  );
}
