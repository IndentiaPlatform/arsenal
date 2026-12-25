export const FULL_CAPABILITIES = {
    copy: true,
    move: true,
    rename: true,
    delete: true,
    mkdir: true,
    download: true,
    search: true,
};
export const READ_ONLY_CAPABILITIES = {
    copy: false,
    move: false,
    rename: false,
    delete: false,
    mkdir: false,
    download: true,
    search: false,
};
/** Cache-sleutel van een locatie (ListingCache). */
export function locationKey(loc) {
    switch (loc.type) {
        case "path":
            return `path:${loc.adapterId}:${loc.path}`;
        case "view":
            return `view:${loc.viewId}`;
        case "search":
            return `search:${loc.adapterId}:${loc.pathPrefix ?? ""}:${loc.query}`;
    }
}
export const DEFAULT_FILE_BROWSER_LABELS = {
    back: "Terug",
    forward: "Vooruit",
    up: "Omhoog",
    refresh: "Vernieuwen",
    searchPlaceholder: "Zoeken in deze bron…",
    sources: "Bronnen",
    favorites: "Favorieten",
    views: "Zoekmappen",
    listView: "Lijstweergave",
    gridView: "Rasterweergave",
    columnName: "Naam",
    columnSize: "Grootte",
    columnModified: "Gewijzigd",
    open: "Openen",
    copy: "Kopiëren",
    cut: "Knippen",
    paste: "Plakken",
    rename: "Hernoemen",
    delete: "Verwijderen",
    download: "Downloaden",
    addFavorite: "Favoriet maken",
    removeFavorite: "Favoriet verwijderen",
    newFolder: "Nieuwe map",
    newFolderName: "Nieuwe map",
    selectAll: "Alles selecteren",
    loadMore: "Meer laden",
    emptyTitle: "Deze map is leeg",
    emptyDescription: "Er zijn geen items om weer te geven.",
    errorTitle: "Laden mislukt",
    retry: "Opnieuw proberen",
    refreshing: "Verversen…",
    viewSection: "Weergave",
    itemsCount: "{count} items",
    selectedCount: "{count} geselecteerd",
    clipboardCopy: "{count} gekopieerd",
    clipboardCut: "{count} geknipt",
    searchBreadcrumb: "Zoeken: {query}",
};
/** Vult "{key}"-placeholders in een label-template. */
export function formatLabel(template, values) {
    return template.replace(/\{(\w+)\}/g, (_, key) => key in values ? String(values[key]) : `{${key}}`);
}
//# sourceMappingURL=types.js.map