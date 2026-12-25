import { type FileBrowserState, type FileBrowserStoreOptions } from "./file-browser-store.js";
import { type BrowserLocation, type FavoriteRef, type FileBrowserLabels, type FileSystemAdapter, type VirtualViewDefinition } from "./types.js";
export type UseFileBrowserOptions = FileBrowserStoreOptions & {
    /** Controlled favorieten; weglaten = interne state met defaultFavorites. */
    favorites?: FavoriteRef[];
    defaultFavorites?: FavoriteRef[];
    onFavoritesChange?: (favorites: FavoriteRef[]) => void;
};
export type BreadcrumbSegment = {
    label: string;
    /** Aanwezig = klikbaar; navigeert naar dit pad in `adapterId`. */
    adapterId?: string;
    path?: string;
};
/** Bouwt breadcrumb-segmenten voor een locatie (adapter-root + padsegmenten). */
export declare function buildBreadcrumbs(loc: BrowserLocation, adapters: FileSystemAdapter[], views: VirtualViewDefinition[] | undefined, labels: Pick<FileBrowserLabels, "views" | "searchBreadcrumb">): BreadcrumbSegment[];
export declare function useFileBrowser(options: UseFileBrowserOptions): {
    navigate: (loc: BrowserLocation) => Promise<void>;
    goBack: () => Promise<void>;
    goForward: () => Promise<void>;
    goUp: () => Promise<void> | undefined;
    openNode: (node: import("./types.js").FileNode) => Promise<void> | undefined;
    openSelected: () => void;
    openView: (viewId: string) => Promise<void>;
    search: (query: string) => Promise<void> | undefined;
    refresh: () => void;
    loadMore: () => Promise<void>;
    prefetch: (path: string) => void;
    select: (node: import("./types.js").FileNode, mods?: {
        meta?: boolean;
        shift?: boolean;
    }) => void;
    selectAll: () => void;
    clearSelection: () => void;
    moveSelection: (delta: number) => void;
    copySelection: (operation: import("./types.js").ClipboardOperation) => void;
    canPaste: boolean;
    paste: (destDir?: string) => Promise<void>;
    isCut: (node: import("./types.js").FileNode) => boolean;
    startRename: (nodeId: string) => void;
    cancelRename: () => void;
    commitRename: (nodeId: string, newName: string) => Promise<void>;
    deleteSelection: () => Promise<void>;
    createFolder: (name?: string) => Promise<void>;
    setViewMode: (mode: import("./types.js").ViewMode) => void;
    toggleSort: (key: import("./types.js").SortKey) => void;
    currentAdapter: FileSystemAdapter | undefined;
    currentView: VirtualViewDefinition | undefined;
    favorites: FavoriteRef[];
    isFavoriteCurrent: boolean;
    toggleFavorite: () => void;
    removeFavorite: (id: string) => void;
    openFavorite: (fav: FavoriteRef) => Promise<void>;
    addFavoriteNode: (node: {
        kind: string;
        path: string;
        name: string;
    }) => void;
    location: BrowserLocation;
    canGoBack: boolean;
    canGoForward: boolean;
    viewMode: import("./types.js").ViewMode;
    sort: import("./types.js").SortState;
    listing: import("./file-browser-store.js").ListingState;
    selectedIds: ReadonlySet<string>;
    clipboard: import("./types.js").ClipboardState | null;
    renamingId: string | null;
    mutationError?: string;
};
export type FileBrowserController = ReturnType<typeof useFileBrowser>;
export type { FileBrowserState };
//# sourceMappingURL=use-file-browser.d.ts.map