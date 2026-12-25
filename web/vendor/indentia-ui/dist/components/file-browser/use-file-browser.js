/**
 * useFileBrowser — React-binding rond de framework-vrije FileBrowserStore
 * (via useSyncExternalStore), plus controlled/uncontrolled favorieten en
 * breadcrumb-opbouw. Geeft één controller-object terug dat de presentatie-
 * componenten (adresbalk, sidebar, lijst/grid, statusbalk) aandrijft.
 */
"use client";
import * as React from "react";
import { pathSegments } from "./paths.js";
import { FileBrowserStore, } from "./file-browser-store.js";
import { formatLabel, } from "./types.js";
/** Bouwt breadcrumb-segmenten voor een locatie (adapter-root + padsegmenten). */
export function buildBreadcrumbs(loc, adapters, views, labels) {
    if (loc.type === "path") {
        const adapter = adapters.find((a) => a.id === loc.adapterId);
        const segments = [
            { label: adapter?.label ?? loc.adapterId, adapterId: loc.adapterId, path: "/" },
        ];
        let acc = "/";
        for (const segment of pathSegments(loc.path)) {
            acc = `${acc}${segment}/`;
            segments.push({ label: segment, adapterId: loc.adapterId, path: acc });
        }
        return segments;
    }
    if (loc.type === "view") {
        const view = views?.find((v) => v.id === loc.viewId);
        return [{ label: labels.views }, { label: view?.name ?? loc.viewId }];
    }
    const adapter = adapters.find((a) => a.id === loc.adapterId);
    return [
        {
            label: adapter?.label ?? loc.adapterId,
            adapterId: loc.adapterId,
            path: loc.pathPrefix ?? "/",
        },
        { label: formatLabel(labels.searchBreadcrumb, { query: loc.query }) },
    ];
}
export function useFileBrowser(options) {
    const { favorites: favoritesProp, defaultFavorites, onFavoritesChange, ...storeOptions } = options;
    // Store eenmalig aanmaken; opties (callbacks, adapters) per render vers houden.
    const [store] = React.useState(() => new FileBrowserStore(storeOptions));
    React.useEffect(() => {
        store.updateOptions(storeOptions);
    });
    const state = React.useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
    // ---- favorieten (controlled met interne fallback) ------------------------
    const [internalFavorites, setInternalFavorites] = React.useState(defaultFavorites ?? []);
    const favorites = favoritesProp ?? internalFavorites;
    const setFavorites = React.useCallback((next) => {
        setInternalFavorites(next);
        onFavoritesChange?.(next);
    }, [onFavoritesChange]);
    const loc = state.location;
    const currentFavorite = loc.type === "path"
        ? favorites.find((f) => f.adapterId === loc.adapterId && f.path === loc.path)
        : undefined;
    const toggleFavorite = React.useCallback(() => {
        if (loc.type !== "path")
            return;
        const adapter = store.currentAdapter;
        if (currentFavorite) {
            setFavorites(favorites.filter((f) => f.id !== currentFavorite.id));
            return;
        }
        const segments = pathSegments(loc.path);
        const label = segments.at(-1) ?? adapter?.label ?? loc.adapterId;
        setFavorites([
            ...favorites,
            {
                id: `${loc.adapterId}:${loc.path}`,
                adapterId: loc.adapterId,
                path: loc.path,
                label,
            },
        ]);
    }, [loc, favorites, currentFavorite, setFavorites, store]);
    const removeFavorite = React.useCallback((id) => setFavorites(favorites.filter((f) => f.id !== id)), [favorites, setFavorites]);
    const openFavorite = React.useCallback((fav) => store.navigate({ type: "path", adapterId: fav.adapterId, path: fav.path }), [store]);
    /** Pint een willekeurige map (bv. via het contextmenu) als favoriet. */
    const addFavoriteNode = React.useCallback((node) => {
        const adapter = store.currentAdapter;
        if (!adapter || node.kind !== "folder")
            return;
        const id = `${adapter.id}:${node.path}`;
        if (favorites.some((f) => f.id === id))
            return;
        setFavorites([
            ...favorites,
            { id, adapterId: adapter.id, path: node.path, label: node.name },
        ]);
    }, [favorites, setFavorites, store]);
    return {
        ...state,
        // navigatie
        navigate: store.navigate.bind(store),
        goBack: store.goBack.bind(store),
        goForward: store.goForward.bind(store),
        goUp: store.goUp.bind(store),
        openNode: store.openNode.bind(store),
        openSelected: store.openSelected.bind(store),
        openView: store.openView.bind(store),
        search: store.search.bind(store),
        refresh: store.refresh.bind(store),
        loadMore: store.loadMore.bind(store),
        prefetch: store.prefetch.bind(store),
        // selectie
        select: store.select.bind(store),
        selectAll: store.selectAll.bind(store),
        clearSelection: store.clearSelection.bind(store),
        moveSelection: store.moveSelection.bind(store),
        // klembord
        copySelection: store.copySelection.bind(store),
        get canPaste() {
            return store.canPaste;
        },
        paste: store.paste.bind(store),
        isCut: store.isCut.bind(store),
        // mutaties
        startRename: store.startRename.bind(store),
        cancelRename: store.cancelRename.bind(store),
        commitRename: store.commitRename.bind(store),
        deleteSelection: store.deleteSelection.bind(store),
        createFolder: store.createFolder.bind(store),
        // weergave
        setViewMode: store.setViewMode.bind(store),
        toggleSort: store.toggleSort.bind(store),
        // afleidingen
        currentAdapter: store.currentAdapter,
        currentView: store.currentView,
        // favorieten
        favorites,
        isFavoriteCurrent: currentFavorite !== undefined,
        toggleFavorite,
        removeFavorite,
        openFavorite,
        addFavoriteNode,
    };
}
//# sourceMappingURL=use-file-browser.js.map