import { useQuery } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { Alert, AlertDescription, AlertTitle } from "@indentia/ui/primitives/alert";
import { queries } from "../api";
import { Loading } from "../components/State";
import { useI18n } from "../i18n/i18n";

/** Renders admin pages for admins only; others get a not-allowed notice. */
export function AdminRoute({ children }: { children: ReactNode }) {
  const { t } = useI18n();
  const me = useQuery(queries.me());
  if (me.isPending) return <Loading />;
  if (!me.data?.is_admin) {
    return (
      <Alert role="alert" className="my-4">
        <AlertTitle>{t("admin.forbidden.title")}</AlertTitle>
        <AlertDescription>{t("admin.forbidden.description")}</AlertDescription>
      </Alert>
    );
  }
  return <>{children}</>;
}
