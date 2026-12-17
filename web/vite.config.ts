import { readFileSync } from "node:fs";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { API_PREFIXES } from "./src/api/prefixes.ts";

// Arsenal web UI. Static build into web/dist; serve behind the same origin as the API.
// The dev server proxies the public REST surfaces to a local backend on :8080.
const BACKEND = process.env.ARSENAL_BACKEND_URL ?? "http://127.0.0.1:8080";
const proxied = [...API_PREFIXES];
// Both server crates inherit the same product version. Use it for every
// UI build, including local and GitHub builds without CI-specific metadata.
const workspace = readFileSync(new URL("../Cargo.toml", import.meta.url), "utf8")
  .split("[workspace.package]")[1]
  ?.split("[")[0];
const version = workspace?.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
if (!version) throw new Error("Missing Arsenal workspace version in Cargo.toml");

export default defineConfig({
  // Router base, e.g. ARSENAL_BASE_PATH=/ui/ (see src/app/base.ts).
  base: process.env.ARSENAL_BASE_PATH ?? "/",
  plugins: [react(), tailwindcss()],
  resolve: {
    // @indentia/ui ships its own React in devDependencies; force one copy.
    dedupe: ["react", "react-dom", "react/jsx-runtime"],
  },
  define: {
    __ARSENAL_VERSION__: JSON.stringify(version),
  },
  server: {
    host: "127.0.0.1",
    port: 15173,
    strictPort: true,
    proxy:
      process.env.VITE_MOCK === "1"
        ? {}
        : Object.fromEntries(proxied.map((p) => [p, { target: BACKEND, changeOrigin: false }])),
  },
  preview: { host: "127.0.0.1", port: 15173, strictPort: true },
  build: { outDir: "dist", emptyOutDir: true, sourcemap: false, copyPublicDir: process.env.VITE_MOCK === "1" },
});
