import { defineConfig, mergeConfig } from "vitest/config";
import viteConfig from "./vite.config.ts";

export default mergeConfig(
  viteConfig,
  defineConfig({
    test: {
      globals: true,
      environment: "jsdom",
      setupFiles: ["./src/test/setup.ts"],
      include: ["src/**/*.test.{ts,tsx}"],
      css: false,
      // Component tests run against the mocks, which serve every call: show the
      // features api/served.ts hides on a backend that does not route them.
      env: { VITE_SHOW_UNSERVED: "1", VITE_STACK: "1" },
      // Long UI flows on a loaded machine (shared CI runners, parallel builds)
      // need more than the 5s default; the assertions are unchanged.
      testTimeout: 20_000,
    },
  }),
);
