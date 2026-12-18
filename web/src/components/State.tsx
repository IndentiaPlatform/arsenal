import type { ReactNode } from "react";
import { Button } from "@indentia/ui/primitives/button";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { Spinner } from "@indentia/ui/primitives/spinner";
import { useI18n } from "../i18n/i18n";
import { ApiError } from "../api/http";
import { servedAll, type Call } from "../api/served";

/**
 * Whether `error` says the backend does not serve the call: 501 (not
 * implemented), 405 (no handler for the method) or a body-less 404 (no route;
 * a missing resource answers 404 with an error envelope). See
 * {@link ApiError.notServed}.
 */
export function isNotServed(error: unknown): boolean {
  return error instanceof ApiError && error.notServed;
}

export function Loading() {
  const { t } = useI18n();
  return (
    <div role="status" className="flex items-center gap-2 p-6 text-sm text-muted-foreground">
      <Spinner role="presentation" aria-hidden="true" aria-label={undefined} />
      <span>{t("common.loading")}</span>
    </div>
  );
}

/** Notice for a feature this backend does not serve: not a failure to retry. */
export function NotServed() {
  const { t } = useI18n();
  return (
    <Alert role="status" className="my-4">
      <AlertTitle>{t("common.notServed")}</AlertTitle>
      <AlertDescription>{t("common.notServedHint")}</AlertDescription>
    </Alert>
  );
}

/** Notice for a page of the standalone IndentiaDB runtime, opened on the full registry. */
export function NativeOnly() {
  const { t } = useI18n();
  return (
    <Alert role="status" className="my-4">
      <AlertTitle>{t("common.nativeOnly")}</AlertTitle>
      <AlertDescription>{t("common.nativeOnlyHint")}</AlertDescription>
    </Alert>
  );
}

/**
 * `children` when this server routes every one of `calls` (api/served.ts),
 * else `fallback` (nothing by default; pass `<NotServed />` for a page).
 */
export function Served({ calls, fallback = null, children }: { calls: Call[]; fallback?: ReactNode; children: ReactNode }) {
  return <>{servedAll(...calls) ? children : fallback}</>;
}

export function ErrorState({ error, onRetry }: { error: unknown; onRetry?: () => void }) {
  const { t } = useI18n();
  // A route this backend does not implement (yet): a notice, not a failure to retry.
  if (isNotServed(error)) return <NotServed />;
  const message = error instanceof Error ? error.message : String(error);
  return (
    <Alert variant="destructive" role="alert" className="my-4">
      <AlertTitle>{t("common.error")}</AlertTitle>
      <AlertDescription>
        <span>{message}</span>
        {onRetry ? (
          <Button variant="outline" size="sm" className="mt-2" onClick={onRetry}>
            {t("common.retry")}
          </Button>
        ) : null}
      </AlertDescription>
    </Alert>
  );
}

export function Empty() {
  const { t } = useI18n();
  return <p className="p-6 text-sm text-muted-foreground">{t("common.empty")}</p>;
}

export function PageTitle({ children }: { children: ReactNode }) {
  return <h1 className="mb-6 text-2xl font-semibold tracking-tight">{children}</h1>;
}
