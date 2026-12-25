/**
 * FileBrowser — gedeelde types voor het bron-agnostische bestandsbrowser-component
 * ("Verkenner"). De component kent geen S3, Graph of HTTP: alle data loopt via
 * een `FileSystemAdapter` (echte bronnen) of een `ViewResolver` (virtuele
 * zoekmappen over een index). Consumers leveren adapters/data/acties als props.
 */
import type { LucideIcon } from "lucide-react";
/** Soort node: map of bestand. */
export type FileNodeKind = "folder" | "file";
/**
 * Eén bestand of map binnen een bron. `path` is uniek binnen de bron;
 * mappen eindigen op "/" (root = "/"). `metadata` is het vrije vlak voor
 * medaillon-stage, tags, project, entiteiten e.d. — virtuele views filteren daarop.
 */
export type FileNode = {
    id: string;
    name: string;
    kind: FileNodeKind;
    path: string;
    size?: number;
    modifiedAt?: string;
    mimeType?: string;
    /** Extensie zonder punt, lowercase ("pdf"). */
    extension?: string;
    thumbnailUrl?: string;
    metadata?: Record<string, string | number | boolean>;
};
/** Eén pagina van een folder-listing; `nextToken` = er is meer (zie `loadMore`). */
export type ListPage = {
    nodes: FileNode[];
    nextToken?: string;
};
export type ListOptions = {
    token?: string;
    pageSize?: number;
};
/**
 * Welke acties de bron ondersteunt. Stuurt welke contextmenu-items en
 * sneltoetsen actief zijn (virtuele views zijn read-only).
 */
export type AdapterCapabilities = {
    copy: boolean;
    move: boolean;
    rename: boolean;
    delete: boolean;
    mkdir: boolean;
    download: boolean;
    search: boolean;
};
export declare const FULL_CAPABILITIES: AdapterCapabilities;
export declare const READ_ONLY_CAPABILITIES: AdapterCapabilities;
/**
 * Bron-abstractie (S3-bucket, medaillon-index, edge-device, …). Alleen `list`
 * is verplicht; mutaties zijn optioneel en moeten met de bijbehorende
 * capability overeenkomen. Implementaties mogen traag zijn — de browser
 * cachet en revalideert via de ListingCache (stale-while-revalidate).
 */
export interface FileSystemAdapter {
    /** Stabiele id, bv. "s3:klantportaal" of "memory". */
    id: string;
    /** Naam in de sidebar en als breadcrumb-root. */
    label: string;
    icon?: LucideIcon;
    capabilities: AdapterCapabilities;
    list(path: string, opts?: ListOptions): Promise<ListPage>;
    copy?(nodes: FileNode[], destDir: string): Promise<void>;
    move?(nodes: FileNode[], destDir: string): Promise<void>;
    rename?(node: FileNode, newName: string): Promise<void>;
    delete?(nodes: FileNode[]): Promise<void>;
    mkdir?(destDir: string, name: string): Promise<void>;
    /** Directe download-/view-URL voor "Openen" en "Downloaden". */
    downloadUrl?(node: FileNode): string;
    /** Recursief zoeken op naam binnen `pathPrefix` (optioneel). */
    search?(query: string, pathPrefix?: string): Promise<FileNode[]>;
}
/**
 * Query van een virtuele view ("zoekmap", Outlook Search Folder-patroon;
 * sluit aan op ADR-036 Collectie+filter). Alle opgegeven dimensies moeten
 * kloppen (AND). `metadata`-waarden matchen exact op gelijkheid.
 */
export type ViewQuery = {
    pathPrefix?: string;
    extensions?: string[];
    mimeTypes?: string[];
    metadata?: Record<string, string | number | boolean>;
    modifiedWithinDays?: number;
    /** Vrije tekst, case-insensitive op naam. */
    text?: string;
};
/** Een virtuele map in de sidebar onder "Zoekmappen". */
export type VirtualViewDefinition = {
    id: string;
    name: string;
    description?: string;
    icon?: LucideIcon;
    query: ViewQuery;
};
/** Resolveert een view tot nodes — bv. over een medaillon-index of graaf-query. */
export type ViewResolver = (view: VirtualViewDefinition) => FileNode[] | Promise<FileNode[]>;
/** Favoriet (pin) in de sidebar; controlled via props zodat consumers kunnen persisteren. */
export type FavoriteRef = {
    id: string;
    adapterId: string;
    path: string;
    label: string;
};
/** Huidige locatie van de browser: een pad, een virtuele view, of zoekresultaten. */
export type BrowserLocation = {
    type: "path";
    adapterId: string;
    path: string;
} | {
    type: "view";
    viewId: string;
} | {
    type: "search";
    adapterId: string;
    query: string;
    pathPrefix?: string;
};
/** Cache-sleutel van een locatie (ListingCache). */
export declare function locationKey(loc: BrowserLocation): string;
export type ViewMode = "list" | "grid";
export type SortKey = "name" | "size" | "modifiedAt";
export type SortDirection = "asc" | "desc";
export type SortState = {
    key: SortKey;
    direction: SortDirection;
};
export type ClipboardOperation = "copy" | "cut";
/** Intern klembord — plakken is alleen binnen de bron van herkomst mogelijk. */
export type ClipboardState = {
    operation: ClipboardOperation;
    sourceAdapterId: string;
    sourceDir: string;
    nodes: FileNode[];
};
/** Label-set voor i18n; Nederlandse defaults, overschrijfbaar per component. */
export type FileBrowserLabels = {
    back: string;
    forward: string;
    up: string;
    refresh: string;
    searchPlaceholder: string;
    sources: string;
    favorites: string;
    views: string;
    listView: string;
    gridView: string;
    columnName: string;
    columnSize: string;
    columnModified: string;
    open: string;
    copy: string;
    cut: string;
    paste: string;
    rename: string;
    delete: string;
    download: string;
    addFavorite: string;
    removeFavorite: string;
    newFolder: string;
    newFolderName: string;
    selectAll: string;
    loadMore: string;
    emptyTitle: string;
    emptyDescription: string;
    errorTitle: string;
    retry: string;
    refreshing: string;
    viewSection: string;
    /** Templates met {count} en {query}/{name} placeholders. */
    itemsCount: string;
    selectedCount: string;
    clipboardCopy: string;
    clipboardCut: string;
    searchBreadcrumb: string;
};
export declare const DEFAULT_FILE_BROWSER_LABELS: FileBrowserLabels;
/** Vult "{key}"-placeholders in een label-template. */
export declare function formatLabel(template: string, values: Record<string, string | number>): string;
//# sourceMappingURL=types.d.ts.map