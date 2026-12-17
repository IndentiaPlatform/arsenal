import { render } from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router";
import { createQueryClient, Providers } from "../app/providers";
import { routes } from "../app/router";
import type { Locale } from "../i18n/messages";

/** Render the full app (routes + providers) at `path`, like the browser would. */
export function renderApp(path = "/", locale: Locale = "en") {
  const client = createQueryClient();
  client.setDefaultOptions({ queries: { ...client.getDefaultOptions().queries, retry: false } });
  const router = createMemoryRouter(routes, { initialEntries: [path] });
  const utils = render(
    <Providers client={client} locale={locale}>
      <RouterProvider router={router} />
    </Providers>,
  );
  return { ...utils, router, client };
}
