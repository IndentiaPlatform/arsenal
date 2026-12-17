import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { API_PREFIXES } from "./src/api/prefixes";

// Indentia Arsenal web UI. Static build into web/dist; the Rust backend serves it.
// The dev server proxies the public REST surfaces to a local backend on :8080.
const BACKEND = process.env.ARSENAL_BACKEND_URL ?? "http://127.0.0.1:8080";
const proxied = [...API_PREFIXES];

export default defineConfig({
  // Router base, e.g. ARSENAL_BASE_PATH=/ui/ (see src/app/base.ts).
  base: process.env.ARSENAL_BASE_PATH ?? "/",
  plugins: [react(), tailwindcss()],
  resolve: {
    // @indentia/ui ships its own React in devDependencies; force one copy.
    dedupe: ["react", "react-dom", "react/jsx-runtime"],
  },
  define: {
    __BUILD_IMAGE_VERSION__: JSON.stringify(process.env.CI_COMMIT_SHORT_SHA ?? "dev"),
  },
  server: {
    host: "127.0.0.1",
    port: 15173,
    strictPort: true,
    proxy: Object.fromEntries(proxied.map((p) => [p, { target: BACKEND, changeOrigin: false }])),
  },
  preview: { host: "127.0.0.1", port: 15173, strictPort: true },
  build: { outDir: "dist", emptyOutDir: true, sourcemap: true },
});
