/// <reference types="vite/client" />

declare const __ARSENAL_VERSION__: string;

interface ImportMetaEnv {
  readonly VITE_MOCK?: string;
  /** REST prefix behind a sub-path front proxy, e.g. `/arsenal` (see api/http.ts). */
  readonly VITE_API_BASE?: string;
  /** Show features whose backend call is unserved (unit tests; see api/served.ts). */
  readonly VITE_SHOW_UNSERVED?: string;
}
