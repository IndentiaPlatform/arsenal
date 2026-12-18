import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { ApiError } from "../api";
import { I18nProvider } from "../i18n/i18n";
import type { Locale } from "../i18n/messages";
import "../session/session"; // installs the silent-refresh-on-401 handler

export function createQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: {
        staleTime: 15_000,
        refetchOnWindowFocus: false,
        // Never retry auth/permission/not-found answers.
        retry: (count, err) =>
          !(err instanceof ApiError && [400, 401, 403, 404].includes(err.status)) && count < 2,
      },
    },
  });
}

export function Providers({ children, client, locale }: { children: ReactNode; client: QueryClient; locale?: Locale }) {
  return (
    <QueryClientProvider client={client}>
      <I18nProvider initial={locale}>{children}</I18nProvider>
    </QueryClientProvider>
  );
}
