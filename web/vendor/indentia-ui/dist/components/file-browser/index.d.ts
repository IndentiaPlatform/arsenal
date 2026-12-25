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
export { FileBrowser, type FileBrowserProps } from "./file-browser.js";
export { buildBreadcrumbs, useFileBrowser, type BreadcrumbSegment, type FileBrowserController, type UseFileBrowserOptions, } from "./use-file-browser.js";
export { FileBrowserStore, type FileBrowserState, type FileBrowserStoreOptions, type ListingState, type ListingStatus, } from "./file-browser-store.js";
export { createMemoryAdapter, seedFile, seedFolder, type MemoryAdapter, type MemoryAdapterOptions, type MemorySeedNode, } from "./memory-adapter.js";
export { createVirtualViewResolver, matchesViewQuery, } from "./virtual-view-adapter.js";
export { createListingCache, ListingCache, type CachedListing, type ListingCacheOptions, } from "./listing-cache.js";
export { formatBytes, formatModified, FileTypeIcon, } from "./file-rows.js";
export { DEFAULT_FILE_BROWSER_LABELS, FULL_CAPABILITIES, READ_ONLY_CAPABILITIES, formatLabel, locationKey, type AdapterCapabilities, type BrowserLocation, type ClipboardOperation, type ClipboardState, type FavoriteRef, type FileBrowserLabels, type FileNode, type FileNodeKind, type FileSystemAdapter, type ListOptions, type ListPage, type SortKey, type SortState, type ViewMode, type ViewQuery, type ViewResolver, type VirtualViewDefinition, } from "./types.js";
//# sourceMappingURL=index.d.ts.map