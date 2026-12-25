/**
 * @indentia/ui/file-browser — de Indentia "Verkenner": bron-agnostisch
 * bestandsbrowser-component (S3, medaillon-index, virtuele zoekmappen).
 *
 * Aparte subpath-export (net als `./notifications`): consumers importeren
 * gericht `import { FileBrowser } from "@indentia/ui/file-browser"`.
 *
 * Snelstart: maak een adapter (`createMemoryAdapter` of een eigen
 * `FileSystemAdapter` rond de S3-BFF), geef 'm mee als prop, klaar. Virtuele
 * views (Outlook Search Folder-patroon) via `views` + `resolveView`.
 */
export { FileBrowser } from "./file-browser.js";
export { buildBreadcrumbs, useFileBrowser, } from "./use-file-browser.js";
export { FileBrowserStore, } from "./file-browser-store.js";
export { createMemoryAdapter, seedFile, seedFolder, } from "./memory-adapter.js";
export { createVirtualViewResolver, matchesViewQuery, } from "./virtual-view-adapter.js";
export { createListingCache, ListingCache, } from "./listing-cache.js";
export { formatBytes, formatModified, FileTypeIcon, } from "./file-rows.js";
export { DEFAULT_FILE_BROWSER_LABELS, FULL_CAPABILITIES, READ_ONLY_CAPABILITIES, formatLabel, locationKey, } from "./types.js";
//# sourceMappingURL=index.js.map