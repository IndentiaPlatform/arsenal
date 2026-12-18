import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { RouterProvider } from "react-router";
import { createQueryClient, Providers } from "./app/providers";
import { createRouter } from "./app/router";
import "@indentia/ui/styles.css";
import "./styles/globals.css";
import "./styles/workbench.css";

async function enableMocks() {
  if (import.meta.env.VITE_MOCK !== "1") return;
  const { worker } = await import("./mocks/browser");
  await worker.start({
    onUnhandledRequest(request, print) {
      if (request.method !== "GET" && request.method !== "HEAD") print.error();
    },
  });
}

enableMocks().then(() => {
  const el = document.getElementById("root");
  if (!el) throw new Error("#root missing");
  createRoot(el).render(
    <StrictMode>
      <Providers client={createQueryClient()}>
        <RouterProvider router={createRouter()} />
      </Providers>
    </StrictMode>,
  );
});
