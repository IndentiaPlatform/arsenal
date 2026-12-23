import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { Navigate, useNavigate, useSearchParams } from "react-router";
import { Attribution, Brand } from "../app/Brand";
import { ServiceUnavailableOverlay, useServiceHealth } from "@indentia/ui";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Button } from "@indentia/ui/primitives/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@indentia/ui/primitives/card";
import { Checkbox } from "@indentia/ui/primitives/checkbox";
import { Field, FieldGroup, FieldLabel } from "@indentia/ui/primitives/field";
import { Input } from "@indentia/ui/primitives/input";
import { Spinner } from "@indentia/ui/primitives/spinner";
import { ApiError, artifactoryPaths, auth, buildUrl, queries, type LoginMode, type LoginResponse, type SsoProviderInfo } from "../api";
import { useI18n } from "../i18n/i18n";
import { safeNext } from "../session/next";
import { maySignedIn, recordTokens } from "../session/session";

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
 * The second sign-in factor: a password, OIDC, or gateway sign-in answered
 * `totp_required` with a pending `totp_token`; the code (or a backup code)
 * exchanges it for a session (`POST /api/v1/auth/totp/verify`).
 */
export function SecondFactorForm({
  totpToken,
  onSignedIn,
}: {
  totpToken: string;
  onSignedIn: (res: LoginResponse) => Promise<void>;
}) {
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

/**
 * Forced TOTP enrollment during login (`totp_enrollment_required: true`):
 * provisions a secret via `/api/v1/auth/totp/enroll/setup`, verifies the first
 * 6-digit code via `/api/v1/auth/totp/enroll/complete`, and shows the generated
 * backup codes before completing sign-in.
 */
export function TotpEnrollmentForm({
  totpToken,
  onSignedIn,
}: {
  totpToken: string;
  onSignedIn: (res: LoginResponse) => Promise<void>;
}) {
  const { t } = useI18n();
  const [code, setCode] = useState("");
  const [enrolledRes, setEnrolledRes] = useState<LoginResponse | null>(null);
  const setup = useQuery({
    queryKey: ["totp-enroll-setup", totpToken],
    queryFn: () => auth.totpEnrollSetup({ totp_token: totpToken }),
    retry: false,
  });
  const complete = useMutation({
    mutationFn: auth.totpEnrollComplete,
    onSuccess: (res) => {
      if (res.backup_codes && res.backup_codes.length > 0) {
        setEnrolledRes(res);
      } else {
        void onSignedIn(res);
      }
    },
  });

  if (enrolledRes) {
    return (
      <div className="flex flex-col gap-4">
        <Alert role="status">
          <AlertTitle>2FA enabled — save your backup codes</AlertTitle>
          <AlertDescription>
            Store these one-time recovery codes in a safe place (e.g. a password manager). They are shown once.
          </AlertDescription>
        </Alert>
        <pre className="rounded-md border bg-muted p-3 font-mono text-xs leading-relaxed select-all">
          {enrolledRes.backup_codes?.join("\n")}
        </pre>
        <Button type="button" onClick={() => void onSignedIn(enrolledRes)}>
          Continue to Arsenal
        </Button>
      </div>
    );
  }

  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        complete.mutate({ totp_token: totpToken, code: code.trim() });
      }}
      className="flex flex-col gap-4"
      noValidate
      aria-busy={complete.isPending}
    >
      <Alert role="status">
        <AlertTitle>Set up two-factor authentication</AlertTitle>
        <AlertDescription>
          Add this secret key to your authenticator app, then enter the 6-digit code below.
        </AlertDescription>
      </Alert>
      {setup.isPending ? (
        <div className="flex items-center gap-2 text-sm text-muted-foreground">
          <Spinner role="presentation" aria-hidden="true" aria-label={undefined} />
          Generating TOTP secret…
        </div>
      ) : setup.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertTitle>{t("login.failedTitle")}</AlertTitle>
          <AlertDescription>{setup.error.message}</AlertDescription>
        </Alert>
      ) : (
        <div className="flex flex-col gap-2 rounded-md border bg-muted/50 p-3 text-xs">
          <div className="font-medium text-muted-foreground">Secret key</div>
          <code className="break-all font-mono text-sm select-all">{setup.data.secret}</code>
          <div className="font-medium text-muted-foreground pt-1">otpauth URI</div>
          <code className="break-all font-mono text-[11px] select-all">{setup.data.qr_code_url}</code>
        </div>
      )}
      <Field>
        <FieldLabel htmlFor="totp-enroll-code">{t("login.totp.code")}</FieldLabel>
        <Input
          id="totp-enroll-code"
          autoComplete="one-time-code"
          inputMode="numeric"
          placeholder="123456"
          value={code}
          onChange={(e) => setCode(e.target.value)}
          required
        />
      </Field>
      {complete.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertTitle>{t("login.failedTitle")}</AlertTitle>
          <AlertDescription>{complete.error.message}</AlertDescription>
        </Alert>
      ) : null}
      <Button type="submit" disabled={complete.isPending || !code.trim() || !setup.isSuccess}>
        {complete.isPending ? <Spinner role="presentation" aria-hidden="true" aria-label={undefined} /> : null}
        Verify and enable 2FA
      </Button>
    </form>
  );
}

/** Finish a sign-in: record the session and continue to `next`. */
/**
 * Forced password change after sign-in (`must_change_password: true`), as on
 * the first sign-in with the generated admin password. The server keeps the
 * API locked until it happens, so the session is only finished afterwards:
 * the change goes to `POST /api/v1/users/me/password`, then the user signs in
 * again with the new password, because a password change ends the session.
 */
export function ForcedPasswordChangeForm({
  username,
  currentPassword,
  onSignedIn,
}: {
  username: string;
  currentPassword: string;
  onSignedIn: (res: LoginResponse) => Promise<void>;
}) {
  const { t } = useI18n();
  const [next, setNext] = useState("");
  const [confirm, setConfirm] = useState("");
  const change = useMutation({
    mutationFn: async () => {
      await auth.changeOwnPassword({ current_password: currentPassword, new_password: next });
      return auth.login({ username, password: next });
    },
    onSuccess: onSignedIn,
  });
  let problem: string | null = null;
  if (next && confirm) {
    if (next === currentPassword) problem = t("profile.password.same");
    else if (next !== confirm) problem = t("profile.password.mismatch");
  }
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!problem) change.mutate();
  };
  return (
    <form onSubmit={submit} className="flex flex-col gap-4" noValidate aria-busy={change.isPending}>
      {/* For password managers: the account this password belongs to. */}
      <input type="text" name="username" autoComplete="username" value={username} readOnly hidden />
      <Alert role="status">
        <AlertTitle>{t("login.forced.title")}</AlertTitle>
        <AlertDescription>{t("login.forced.prompt")}</AlertDescription>
      </Alert>
      <FieldGroup className="gap-4">
        <Field>
          <FieldLabel htmlFor="new-password">{t("profile.password.new")}</FieldLabel>
          <Input
            id="new-password"
            type="password"
            autoComplete="new-password"
            autoFocus
            value={next}
            onChange={(e) => setNext(e.target.value)}
            required
          />
        </Field>
        <Field>
          <FieldLabel htmlFor="confirm-password">{t("profile.password.confirm")}</FieldLabel>
          <Input
            id="confirm-password"
            type="password"
            autoComplete="new-password"
            value={confirm}
            onChange={(e) => setConfirm(e.target.value)}
            required
          />
        </Field>
      </FieldGroup>
      {problem ? (
        <p role="alert" className="text-sm text-destructive">
          {problem}
        </p>
      ) : null}
      {change.isError ? (
        <Alert variant="destructive" role="alert">
          <AlertTitle>{t("login.failedTitle")}</AlertTitle>
          <AlertDescription>{t("login.forced.failed", { message: change.error.message })}</AlertDescription>
        </Alert>
      ) : null}
      <Button type="submit" disabled={change.isPending || !next || !confirm || problem !== null}>
        {change.isPending ? <Spinner role="presentation" aria-hidden="true" aria-label={undefined} /> : null}
        {change.isPending ? t("login.forced.saving") : t("login.forced.submit")}
      </Button>
    </form>
  );
}

export function useFinishSignIn(next: string) {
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
  const [totpState, setTotpState] = useState<{ token: string; mode: "verify" | "enroll" } | null>(null);
  const [mustChange, setMustChange] = useState(false);

  const login = useMutation({
    mutationFn: auth.login,
    onSuccess: async (res) => {
      storeRemembered(username, remember);
      if (res?.totp_enrollment_required && res.totp_token) {
        setTotpState({ token: res.totp_token, mode: "enroll" });
        return;
      }
      if (res?.totp_required && res.totp_token) {
        setTotpState({ token: res.totp_token, mode: "verify" });
        return;
      }
      if (res?.must_change_password) {
        setMustChange(true);
        return;
      }
      await finish(res);
    },
  });

  const submit = (e: FormEvent) => {
    e.preventDefault();
    login.mutate({ username, password });
  };

  if (totpState?.mode === "enroll") return <TotpEnrollmentForm totpToken={totpState.token} onSignedIn={finish} />;
  if (totpState?.mode === "verify") return <SecondFactorForm totpToken={totpState.token} onSignedIn={finish} />;
  if (mustChange) {
    return <ForcedPasswordChangeForm username={username} currentPassword={password} onSignedIn={finish} />;
  }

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

/** OIDC and SAML providers: the ones a button (or a redirect) can start. */
const browserSso = (providers: SsoProviderInfo[]) =>
  providers.filter((p) => p.provider_type === "oidc" || p.provider_type === "saml");

/** Leave for the provider's login, remembering where to come back to. */
function startSso(p: SsoProviderInfo, next: string) {
  try {
    sessionStorage.setItem("arsenal.sso.next", safeNext(next));
  } catch {
    /* Continue without a return path. */
  }
  const protocol = p.provider_type === "saml" ? "saml" : "oidc";
  leave.to(buildUrl("/api/v1/auth/sso/" + protocol + "/" + encodeURIComponent(p.id) + "/login"));
}

/** Full-page navigation off the SPA, as an object so tests can observe it. */
export const leave = { to: (url: string) => window.location.assign(url) };

/**
 * The provider `sso_redirect` sends the browser to: the configured one, else
 * the only one. With several and none configured there is no single target,
 * and the page shows the buttons instead.
 */
export function redirectTarget(providers: SsoProviderInfo[], configured: string | null) {
  const sso = browserSso(providers);
  return sso.find((p) => p.id === configured) ?? (sso.length === 1 ? sso[0] : undefined);
}

function OidcButtons({ providers, next }: { providers: SsoProviderInfo[]; next: string }) {
  const { t } = useI18n();
  const oidc = browserSso(providers);
  if (oidc.length === 0) return null;
  return (
    <div className="flex flex-col gap-2">
      {oidc.map((p) => (
        <Button key={p.id} type="button" onClick={() => startSso(p, next)}>
          {t("login.sso.with", { name: p.name })}
        </Button>
      ))}
    </div>
  );
}

/**
 * Behind the Indentia gateway the visitor is already signed in to their
 * Indentia account, so the page first asks the backend for a session for that
 * account (`POST /api/v1/auth/sso/gate`). When no gateway is present, enabled
 * OIDC providers are shown as the
 * primary sign-in option, with local credentials + TOTP as fallback.
 */
function SignIn({
  next,
  auto,
  mode,
  ssoProvider,
  signedOut,
}: {
  next: string;
  auto: boolean;
  mode: LoginMode;
  ssoProvider: string | null;
  signedOut: boolean;
}) {
  const { t, locale } = useI18n();
  const redirected = useRef(false);
  const finish = useFinishSignIn(next);
  const started = useRef(false);
  const gate = useMutation({
    mutationFn: auth.gate,
    onSuccess: async (res) => {
      if (res?.totp_required || res?.totp_enrollment_required || !res?.access_token) return;
      await finish(res);
    },
  });
  const providers = useQuery({
    queryKey: ["sso-providers"],
    queryFn: ({ signal }) => auth.ssoProviders(signal),
    retry: false,
    staleTime: 60_000,
  });

  const { mutate } = gate;
  useEffect(() => {
    if (!auto || started.current) return;
    started.current = true;
    mutate();
  }, [auto, mutate]);

  // `sso_redirect`: straight to the provider once it is known, unless the
  // gateway sign-in is still being tried or the user just signed out (the
  // provider's own session would sign them straight back in).
  const gateBusy = auto && (gate.isIdle || gate.isPending || gate.isSuccess);
  const target =
    mode === "sso_redirect" && !signedOut && !gateBusy ? redirectTarget(providers.data ?? [], ssoProvider) : undefined;
  useEffect(() => {
    if (!target || redirected.current) return;
    redirected.current = true;
    startSso(target, next);
  }, [target, next]);

  const signedIn =
    gate.isSuccess &&
    !gate.data?.totp_required &&
    !gate.data?.totp_enrollment_required &&
    Boolean(gate.data?.access_token);
  if (gate.isPending || (auto && gate.isIdle) || signedIn) {
    return (
      <div role="status" className="flex items-center gap-3 text-sm text-muted-foreground">
        <Spinner role="presentation" aria-hidden="true" aria-label={undefined} />
        {t("login.gate.signingIn")}
      </div>
    );
  }
  if (target) {
    return (
      <div role="status" className="flex items-center gap-3 text-sm text-muted-foreground">
        <Spinner role="presentation" aria-hidden="true" aria-label={undefined} />
        {t("login.sso.redirecting", { name: target.name })}
      </div>
    );
  }
  if (mode !== "form" && providers.isPending) {
    return (
      <div role="status" className="flex items-center gap-3 text-sm text-muted-foreground">
        <Spinner role="presentation" aria-hidden="true" aria-label={undefined} />
        {t("login.sso.loading")}
      </div>
    );
  }
  if (gate.data?.totp_enrollment_required && gate.data.totp_token) {
    return <TotpEnrollmentForm totpToken={gate.data.totp_token} onSignedIn={finish} />;
  }
  if (gate.data?.totp_required && gate.data.totp_token) {
    return <SecondFactorForm totpToken={gate.data.totp_token} onSignedIn={finish} />;
  }
  const noGateway = import.meta.env.VITE_STACK !== "1" || (gate.error instanceof ApiError && gate.error.status === 404);
  const ssoList = providers.data ?? [];
  const hasOidc = browserSso(ssoList).length > 0;
  // SSO only: the local form is hidden, but only while a provider can take
  // its place, so a broken or missing provider never locks everyone out.
  const ssoOnly = mode !== "form" && hasOidc;

  return (
    <div className="flex flex-col gap-4">
      {providers.isError && (
        <p className="ar-caption">
          {locale === "nl" ? "SSO-providers konden niet worden geladen." : "Unable to load SSO providers."}{" "}
          <button type="button" className="text-primary" onClick={() => providers.refetch()}>
            {t("common.retry")}
          </button>
        </p>
      )}
      {ssoOnly && signedOut ? <p role="status">{t("login.sso.signedOut")}</p> : null}
      {hasOidc ? (
        <>
          <OidcButtons next={next} providers={ssoList} />
          {noGateway && !ssoOnly && <p className="text-center text-xs text-muted-foreground">{t("login.gate.or")}</p>}
        </>
      ) : null}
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
          {!ssoOnly && <p className="text-center text-xs text-muted-foreground">{t("login.gate.or")}</p>}
        </>
      )}
      {ssoOnly ? null : <LoginForm next={next} />}
    </div>
  );
}

/**
 * `/login`: sign in with OIDC, host-gate SSO, or native auth
 * endpoints (+ TOTP challenge/enrollment), then continue to `?next=`.
 *
 * The administrator's sign-in page setting (`ui.login_page`) picks what is
 * offered once an OIDC or SAML provider is enabled: SSO buttons with the local
 * form (`form`), SSO buttons only (`sso`) or no page at all (`sso_redirect`).
 * `?local` always shows the full page; `?signed_out` stops the redirect.
 */
export function LoginPage() {
  const { t } = useI18n();
  const [params] = useSearchParams();
  const next = safeNext(params.get("next"));
  // Ask who is signed in only where a session may exist (session/session.ts maySignedIn).
  const session = maySignedIn();
  const me = useQuery({ ...queries.me(), staleTime: 0, enabled: session });
  // `?local` forces the full page (local form included) whatever the mode,
  // for an administrator when the identity provider is down.
  const local = params.has("local");
  const loginPage = useQuery({
    queryKey: ["login-page"],
    queryFn: ({ signal }) => auth.loginPage(signal),
    retry: false,
    staleTime: 60_000,
    enabled: !local,
  });
  // Unreadable or forced local: the form, which is the fail-safe.
  const mode: LoginMode = local ? "form" : (loginPage.data?.mode ?? "form");

  if (me.isSuccess) return <Navigate to={next} replace />;
  const pending = (session && me.isPending) || (!local && loginPage.isPending);

  return (
    <main className="ar-login relative flex min-h-screen items-center justify-center bg-muted/40 p-6">
      {pending ? (
        <div className="flex flex-col items-center gap-6">
          <Brand />
          <div role="status" aria-label={t("login.checking")}>
            <Spinner role="presentation" aria-hidden="true" aria-label={undefined} className="size-6" />
          </div>
        </div>
      ) : (
        <Card className="w-full max-w-sm">
          <CardHeader>
            <div className="mb-2">
              <Brand />
            </div>
            <CardTitle>
              <h1 className="text-xl">{t("login.title")}</h1>
            </CardTitle>
            <CardDescription>{t(mode === "form" ? "login.subtitle" : "login.sso.subtitle")}</CardDescription>
          </CardHeader>
          <CardContent>
            <SignIn
              next={next}
              auto={import.meta.env.VITE_STACK === "1" && !params.has("signed_out") && !local}
              mode={mode}
              ssoProvider={loginPage.data?.sso_provider ?? null}
              signedOut={params.has("signed_out")}
            />
          </CardContent>
        </Card>
      )}
      <Attribution platform />
      <ServiceHealth />
    </main>
  );
}
