/**
 * FileBrowserStore — framework-vrije kern van de FileBrowser: navigatie met
 * back/forward-geschiedenis, selectie, klembord (kopiëren/knippen/plakken),
 * sortering en de dataflow met stale-while-revalidate-caching.
 *
 * Snelheidsmodel (belangrijk bij trage bronnen als S3 of IndentiaGraph):
 * - een eerder bezochte locatie toont direct uit de ListingCache en
 *   revalideert op de achtergrond (`refreshing` = true in de statusbalk);
 * - `prefetch(path)` warmt de cache bij hover, nog vóór de gebruiker klikt;
 * - mutaties patchen de cache optimistisch en revalideren daarna;
 * - verlopen responses van verlaten locaties worden genegeerd (sequencing).
 *
 * De store is bewust React-vrij zodat hij los te testen is; `useFileBrowser`
 * bindt hem via useSyncExternalStore.
 */
import { ListingCache } from "./listing-cache.js";
import { type BrowserLocation, type ClipboardOperation, type ClipboardState, type FileNode, type FileSystemAdapter, type SortKey, type SortState, type ViewMode, type ViewResolver, type VirtualViewDefinition } from "./types.js";
export type ListingStatus = "loading" | "ready" | "error";
export type ListingState = {
    /** Zichtbare nodes, gesorteerd (mappen eerst). */
    nodes: FileNode[];
    status: ListingStatus;
    error?: string;
    /** Achtergrond-revalidate actief terwijl cache-content al zichtbaar is. */
    refreshing: boolean;
    nextToken?: string;
};
export type FileBrowserState = {
    location: BrowserLocation;
    canGoBack: boolean;
    canGoForward: boolean;
    viewMode: ViewMode;
    sort: SortState;
    listing: ListingState;
    selectedIds: ReadonlySet<string>;
    clipboard: ClipboardState | null;
    renamingId: string | null;
    /** Fout van de laatste mutatie (getoond in de statusbalk, geen full-screen). */
    mutationError?: string;
};
export type FileBrowserStoreOptions = {
    adapters: FileSystemAdapter[];
    views?: VirtualViewDefinition[];
    resolveView?: ViewResolver;
    cache?: ListingCache;
    /** Paginagrootte voor adapters met nextToken. Default 100. */
    pageSize?: number;
    initialLocation?: BrowserLocation;
    onOpenFile?: (node: FileNode, ctx: {
        adapter?: FileSystemAdapter;
    }) => void;
    onNavigate?: (loc: BrowserLocation) => void;
};
export declare class FileBrowserStore {
    private listeners;
    private opts;
    private cache;
    private seq;
    private history;
    private historyIndex;
    private viewMode;
    private sort;
    private selected;
    private clipboard;
    private renamingId;
    private listing;
    private mutationError;
    private snapshot;
    constructor(opts: FileBrowserStoreOptions);
    /** Houdt callbacks en lijsten vers zonder de store opnieuw te bouwen. */
    updateOptions(opts: Partial<FileBrowserStoreOptions>): void;
    subscribe: (listener: () => void) => (() => void);
    getSnapshot: () => FileBrowserState;
    private commit;
    private buildSnapshot;
    private defaultLocation;
    adapterFor(loc: BrowserLocation): FileSystemAdapter | undefined;
    get currentAdapter(): FileSystemAdapter | undefined;
    get currentView(): VirtualViewDefinition | undefined;
    private get pageSize();
    private get location();
    /** Gesorteerde zichtbare nodes: altijd mappen eerst, dan op sorteersleutel. */
    private applySort;
    private selectedNodes;
    private fetchFirstPage;
    /**
     * Laadt de huidige locatie. Toont eerst cache (ook stale) en revalideert
     * op de achtergrond; zonder cache volgt een laad-state.
     */
    private loadCurrent;
    /** Laadt de volgende pagina (nextToken) en plakt die aan de huidige lijst. */
    loadMore(): Promise<void>;
    /** Verversen: zichtbare inhoud behouden en op de achtergrond hervalideren. */
    refresh(): void;
    /**
     * Achtergrond-revalidate van de huidige locatie: de getoonde nodes blijven
     * staan (geen laad-flits), `refreshing` signaleert de activiteit.
     */
    private revalidateCurrent;
    /**
     * Prefetch een map (bv. bij hover) zodat openen direct uit cache toont.
     * Vuurt niet als er al een verse entry ligt; faalt stil.
     */
    prefetch(path: string): void;
    navigate(loc: BrowserLocation): Promise<void>;
    goBack(): Promise<void>;
    goForward(): Promise<void>;
    goUp(): Promise<void> | undefined;
    openNode(node: FileNode): Promise<void> | undefined;
    openSelected(): void;
    openView(viewId: string): Promise<void>;
    search(query: string): Promise<void> | undefined;
    select(node: FileNode, mods?: {
        meta?: boolean;
        shift?: boolean;
    }): void;
    selectAll(): void;
    clearSelection(): void;
    /** Pijltjestoetsen: verplaats de selectie één stap in de zichtbare lijst. */
    moveSelection(delta: number): void;
    copySelection(operation: ClipboardOperation): void;
    get canPaste(): boolean;
    /** Knip-selectie wordt in de UI gedimd getoond. */
    isCut(node: FileNode): boolean;
    paste(destDir?: string): Promise<void>;
    startRename(nodeId: string): void;
    cancelRename(): void;
    commitRename(nodeId: string, newName: string): Promise<void>;
    deleteSelection(): Promise<void>;
    createFolder(name?: string): Promise<void>;
    /**
     * Invalideert een map-listing én alles daaronder (prefix), zodat mutaties
     * in submappen nooit stale caches achterlaten.
     */
    private invalidateDir;
    setViewMode(mode: ViewMode): void;
    toggleSort(key: SortKey): void;
}
//# sourceMappingURL=file-browser-store.d.ts.map