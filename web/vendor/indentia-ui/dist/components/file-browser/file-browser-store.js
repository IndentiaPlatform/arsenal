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
import { parentPath } from "./paths.js";
import { locationKey, } from "./types.js";
const EMPTY_LISTING = {
    nodes: [],
    status: "loading",
    refreshing: false,
};
export class FileBrowserStore {
    listeners = new Set();
    opts;
    cache;
    seq = 0;
    history;
    historyIndex;
    viewMode = "list";
    sort = { key: "name", direction: "asc" };
    selected = new Set();
    clipboard = null;
    renamingId = null;
    listing = EMPTY_LISTING;
    mutationError;
    snapshot;
    constructor(opts) {
        this.opts = opts;
        this.cache = opts.cache ?? new ListingCache();
        const initial = opts.initialLocation ?? this.defaultLocation(opts.adapters);
        this.history = [initial];
        this.historyIndex = 0;
        this.snapshot = this.buildSnapshot();
        void this.loadCurrent(false);
    }
    /** Houdt callbacks en lijsten vers zonder de store opnieuw te bouwen. */
    updateOptions(opts) {
        this.opts = { ...this.opts, ...opts };
    }
    // ---- React-binding -------------------------------------------------------
    subscribe = (listener) => {
        this.listeners.add(listener);
        return () => this.listeners.delete(listener);
    };
    getSnapshot = () => this.snapshot;
    commit() {
        this.snapshot = this.buildSnapshot();
        for (const listener of this.listeners)
            listener();
    }
    buildSnapshot() {
        return {
            location: this.history[this.historyIndex],
            canGoBack: this.historyIndex > 0,
            canGoForward: this.historyIndex < this.history.length - 1,
            viewMode: this.viewMode,
            sort: this.sort,
            listing: this.listing,
            selectedIds: this.selected,
            clipboard: this.clipboard,
            renamingId: this.renamingId,
            mutationError: this.mutationError,
        };
    }
    // ---- helpers --------------------------------------------------------------
    defaultLocation(adapters) {
        const first = adapters[0];
        if (!first)
            throw new Error("FileBrowser heeft minstens één adapter nodig");
        return { type: "path", adapterId: first.id, path: "/" };
    }
    adapterFor(loc) {
        const id = loc.type === "view" ? undefined : loc.adapterId;
        return this.opts.adapters.find((a) => a.id === id);
    }
    get currentAdapter() {
        return this.adapterFor(this.snapshot.location);
    }
    get currentView() {
        const loc = this.snapshot.location;
        return loc.type === "view"
            ? this.opts.views?.find((v) => v.id === loc.viewId)
            : undefined;
    }
    get pageSize() {
        return this.opts.pageSize ?? 100;
    }
    get location() {
        return this.history[this.historyIndex];
    }
    /** Gesorteerde zichtbare nodes: altijd mappen eerst, dan op sorteersleutel. */
    applySort(nodes) {
        const { key, direction } = this.sort;
        const dir = direction === "asc" ? 1 : -1;
        const value = (n) => {
            if (key === "name")
                return n.name.toLocaleLowerCase("nl");
            if (key === "size")
                return n.size ?? -1;
            return n.modifiedAt ?? "";
        };
        return [...nodes].sort((a, b) => {
            if (a.kind !== b.kind)
                return a.kind === "folder" ? -1 : 1;
            const va = value(a);
            const vb = value(b);
            const cmp = typeof va === "string" && typeof vb === "string"
                ? va.localeCompare(vb, "nl")
                : va < vb
                    ? -1
                    : va > vb
                        ? 1
                        : 0;
            return cmp * dir;
        });
    }
    selectedNodes() {
        return this.listing.nodes.filter((n) => this.selected.has(n.id));
    }
    // ---- dataflow (SWR) -------------------------------------------------------
    async fetchFirstPage(loc) {
        if (loc.type === "path") {
            const adapter = this.adapterFor(loc);
            if (!adapter)
                throw new Error(`Onbekende bron: ${loc.adapterId}`);
            return adapter.list(loc.path, { pageSize: this.pageSize });
        }
        if (loc.type === "view") {
            const view = this.opts.views?.find((v) => v.id === loc.viewId);
            if (!view || !this.opts.resolveView) {
                throw new Error("Onbekende zoekmap");
            }
            return { nodes: await this.opts.resolveView(view) };
        }
        const adapter = this.adapterFor(loc);
        if (!adapter?.search)
            throw new Error("Deze bron ondersteunt geen zoeken");
        return { nodes: await adapter.search(loc.query, loc.pathPrefix) };
    }
    /**
     * Laadt de huidige locatie. Toont eerst cache (ook stale) en revalideert
     * op de achtergrond; zonder cache volgt een laad-state.
     */
    async loadCurrent(force) {
        const loc = this.location;
        const key = locationKey(loc);
        const cached = this.cache.get(key);
        const fresh = !force && this.cache.isFresh(key);
        const seq = ++this.seq;
        if (cached && !force) {
            this.listing = {
                nodes: this.applySort(cached.nodes),
                status: "ready",
                refreshing: !fresh,
                nextToken: cached.nextToken,
            };
            this.commit();
            if (fresh)
                return;
        }
        else {
            this.listing = {
                nodes: cached ? this.applySort(cached.nodes) : [],
                status: cached ? "ready" : "loading",
                refreshing: true,
                nextToken: cached?.nextToken,
            };
            this.commit();
        }
        try {
            const page = await this.fetchFirstPage(loc);
            this.cache.set(key, page);
            if (seq !== this.seq)
                return; // gebruiker is intussen verder genavigeerd
            this.listing = {
                nodes: this.applySort(page.nodes),
                status: "ready",
                refreshing: false,
                nextToken: page.nextToken,
            };
            this.commit();
        }
        catch (error) {
            if (seq !== this.seq)
                return;
            this.listing = {
                nodes: cached ? this.applySort(cached.nodes) : [],
                status: cached ? "ready" : "error",
                refreshing: false,
                error: error instanceof Error ? error.message : String(error),
            };
            this.commit();
        }
    }
    /** Laadt de volgende pagina (nextToken) en plakt die aan de huidige lijst. */
    async loadMore() {
        const loc = this.location;
        if (loc.type !== "path" || !this.listing.nextToken)
            return;
        const adapter = this.adapterFor(loc);
        if (!adapter)
            return;
        const seq = this.seq;
        const token = this.listing.nextToken;
        try {
            const page = await adapter.list(loc.path, {
                pageSize: this.pageSize,
                token,
            });
            this.cache.append(locationKey(loc), page);
            if (seq !== this.seq)
                return;
            this.listing = {
                ...this.listing,
                nodes: this.applySort([...this.listing.nodes, ...page.nodes]),
                nextToken: page.nextToken,
            };
            this.commit();
        }
        catch {
            // Stil falen: de bestaande pagina's blijven bruikbaar.
        }
    }
    /** Verversen: zichtbare inhoud behouden en op de achtergrond hervalideren. */
    refresh() {
        if (this.cache.get(locationKey(this.location))) {
            void this.revalidateCurrent();
        }
        else {
            void this.loadCurrent(true);
        }
    }
    /**
     * Achtergrond-revalidate van de huidige locatie: de getoonde nodes blijven
     * staan (geen laad-flits), `refreshing` signaleert de activiteit.
     */
    async revalidateCurrent() {
        const loc = this.location;
        const key = locationKey(loc);
        const seq = ++this.seq;
        this.listing = { ...this.listing, refreshing: true };
        this.commit();
        try {
            const page = await this.fetchFirstPage(loc);
            this.cache.set(key, page);
            if (seq !== this.seq)
                return;
            this.listing = {
                nodes: this.applySort(page.nodes),
                status: "ready",
                refreshing: false,
                nextToken: page.nextToken,
            };
            this.commit();
        }
        catch {
            if (seq !== this.seq)
                return;
            this.listing = { ...this.listing, refreshing: false };
            this.commit();
        }
    }
    /**
     * Prefetch een map (bv. bij hover) zodat openen direct uit cache toont.
     * Vuurt niet als er al een verse entry ligt; faalt stil.
     */
    prefetch(path) {
        const loc = this.location;
        const adapter = this.currentAdapter;
        if (!adapter || loc.type !== "path")
            return;
        const key = locationKey({ type: "path", adapterId: adapter.id, path });
        if (this.cache.isFresh(key))
            return;
        adapter
            .list(path, { pageSize: this.pageSize })
            .then((page) => this.cache.set(key, page))
            .catch(() => undefined);
    }
    // ---- navigatie ------------------------------------------------------------
    navigate(loc) {
        const current = this.location;
        if (locationKey(current) === locationKey(loc) &&
            this.listing.status === "ready") {
            return Promise.resolve();
        }
        this.history = this.history.slice(0, this.historyIndex + 1);
        this.history.push(loc);
        this.historyIndex = this.history.length - 1;
        this.selected = new Set();
        this.renamingId = null;
        this.mutationError = undefined;
        this.opts.onNavigate?.(loc);
        return this.loadCurrent(false);
    }
    goBack() {
        if (this.historyIndex === 0)
            return Promise.resolve();
        this.historyIndex -= 1;
        this.selected = new Set();
        this.renamingId = null;
        return this.loadCurrent(false);
    }
    goForward() {
        if (this.historyIndex >= this.history.length - 1)
            return Promise.resolve();
        this.historyIndex += 1;
        this.selected = new Set();
        this.renamingId = null;
        return this.loadCurrent(false);
    }
    goUp() {
        const loc = this.location;
        if (loc.type === "path" && loc.path !== "/") {
            return this.navigate({
                type: "path",
                adapterId: loc.adapterId,
                path: parentPath(loc.path),
            });
        }
        if (loc.type === "search") {
            return this.navigate({
                type: "path",
                adapterId: loc.adapterId,
                path: loc.pathPrefix ?? "/",
            });
        }
        return undefined;
    }
    openNode(node) {
        const loc = this.location;
        const adapter = this.currentAdapter;
        if (node.kind === "folder") {
            if (loc.type === "path" || loc.type === "search") {
                return this.navigate({
                    type: "path",
                    adapterId: loc.adapterId,
                    path: node.path,
                });
            }
            return undefined;
        }
        if (this.opts.onOpenFile) {
            this.opts.onOpenFile(node, { adapter });
            return undefined;
        }
        if (adapter?.capabilities.download && adapter.downloadUrl) {
            const url = adapter.downloadUrl(node);
            if (typeof window !== "undefined") {
                window.open(url, "_blank", "noopener,noreferrer");
            }
        }
        return undefined;
    }
    openSelected() {
        const nodes = this.selectedNodes();
        if (nodes.length === 1)
            void this.openNode(nodes[0]);
    }
    openView(viewId) {
        return this.navigate({ type: "view", viewId });
    }
    search(query) {
        const loc = this.location;
        const adapter = this.currentAdapter;
        const q = query.trim();
        if (!q || !adapter?.capabilities.search)
            return undefined;
        const adapterId = loc.type === "view" ? adapter.id : loc.adapterId;
        // Zoeken vanuit een zoekresultaat behoudt de oorspronkelijke map-scope.
        const pathPrefix = loc.type === "path"
            ? loc.path
            : loc.type === "search"
                ? loc.pathPrefix
                : undefined;
        return this.navigate({ type: "search", adapterId, query: q, pathPrefix });
    }
    // ---- selectie ---------------------------------------------------------------
    select(node, mods = {}) {
        const next = new Set(this.selected);
        if (mods.shift && this.selected.size > 0) {
            const ids = this.listing.nodes.map((n) => n.id);
            const anchor = ids.indexOf([...this.selected].at(-1) ?? "");
            const target = ids.indexOf(node.id);
            if (anchor >= 0 && target >= 0) {
                const [from, to] = anchor < target ? [anchor, target] : [target, anchor];
                for (const id of ids.slice(from, to + 1))
                    next.add(id);
            }
            else {
                next.add(node.id);
            }
        }
        else if (mods.meta) {
            if (next.has(node.id))
                next.delete(node.id);
            else
                next.add(node.id);
        }
        else {
            next.clear();
            next.add(node.id);
        }
        this.selected = next;
        this.commit();
    }
    selectAll() {
        this.selected = new Set(this.listing.nodes.map((n) => n.id));
        this.commit();
    }
    clearSelection() {
        if (this.selected.size === 0)
            return;
        this.selected = new Set();
        this.commit();
    }
    /** Pijltjestoetsen: verplaats de selectie één stap in de zichtbare lijst. */
    moveSelection(delta) {
        const nodes = this.listing.nodes;
        if (nodes.length === 0)
            return;
        const lastId = [...this.selected].at(-1);
        const index = nodes.findIndex((n) => n.id === lastId);
        const nextIndex = index < 0
            ? delta > 0
                ? 0
                : nodes.length - 1
            : Math.min(nodes.length - 1, Math.max(0, index + delta));
        this.selected = new Set([nodes[nextIndex].id]);
        this.commit();
    }
    // ---- klembord ----------------------------------------------------------------
    copySelection(operation) {
        const adapter = this.currentAdapter;
        const loc = this.location;
        if (!adapter || loc.type === "view")
            return;
        const nodes = this.selectedNodes();
        if (nodes.length === 0)
            return;
        if (operation === "copy" && !adapter.capabilities.copy)
            return;
        if (operation === "cut" && !adapter.capabilities.move)
            return;
        this.clipboard = {
            operation,
            sourceAdapterId: adapter.id,
            sourceDir: loc.type === "path" ? loc.path : "/",
            nodes,
        };
        this.commit();
    }
    get canPaste() {
        const loc = this.location;
        if (!this.clipboard || loc.type !== "path")
            return false;
        if (this.clipboard.sourceAdapterId !== loc.adapterId)
            return false;
        const adapter = this.currentAdapter;
        if (!adapter)
            return false;
        return this.clipboard.operation === "copy"
            ? adapter.capabilities.copy
            : adapter.capabilities.move;
    }
    /** Knip-selectie wordt in de UI gedimd getoond. */
    isCut(node) {
        return (this.clipboard?.operation === "cut" &&
            this.clipboard.nodes.some((n) => n.id === node.id));
    }
    async paste(destDir) {
        const loc = this.location;
        const adapter = this.currentAdapter;
        const dest = destDir ?? (loc.type === "path" ? loc.path : undefined);
        if (!this.canPaste || !this.clipboard || !adapter || !dest) {
            return;
        }
        const { operation, sourceDir, nodes } = this.clipboard;
        this.mutationError = undefined;
        try {
            if (operation === "copy") {
                if (!adapter.copy)
                    return;
                await adapter.copy(nodes, dest);
            }
            else {
                if (!adapter.move)
                    return;
                await adapter.move(nodes, dest);
                this.clipboard = null;
                // Optimistisch: verplaatste nodes verdwijnen direct uit alle caches.
                this.cache.patchAll((cached) => cached.filter((n) => !nodes.some((m) => m.id === n.id)));
                for (const n of nodes) {
                    if (n.kind === "folder")
                        this.invalidateDir(adapter.id, n.path);
                }
                if (sourceDir !== dest)
                    this.invalidateDir(adapter.id, sourceDir);
            }
            await this.revalidateCurrent();
        }
        catch (error) {
            this.mutationError = error instanceof Error ? error.message : String(error);
            await this.revalidateCurrent();
        }
    }
    // ---- mutaties ---------------------------------------------------------------
    startRename(nodeId) {
        const adapter = this.currentAdapter;
        if (!adapter?.capabilities.rename)
            return;
        this.renamingId = nodeId;
        this.commit();
    }
    cancelRename() {
        this.renamingId = null;
        this.commit();
    }
    async commitRename(nodeId, newName) {
        const adapter = this.currentAdapter;
        const node = this.listing.nodes.find((n) => n.id === nodeId);
        this.renamingId = null;
        if (!adapter?.rename || !node || !newName.trim() || newName === node.name) {
            this.commit();
            return;
        }
        this.mutationError = undefined;
        try {
            await adapter.rename(node, newName.trim());
            if (node.kind === "folder")
                this.invalidateDir(adapter.id, node.path);
            await this.revalidateCurrent();
        }
        catch (error) {
            this.mutationError = error instanceof Error ? error.message : String(error);
            await this.revalidateCurrent();
        }
    }
    async deleteSelection() {
        const adapter = this.currentAdapter;
        if (!adapter?.delete || !adapter.capabilities.delete)
            return;
        const nodes = this.selectedNodes();
        if (nodes.length === 0)
            return;
        this.mutationError = undefined;
        try {
            await adapter.delete(nodes);
            this.selected = new Set();
            this.cache.patchAll((cached) => cached.filter((n) => !nodes.some((m) => m.id === n.id)));
            for (const n of nodes) {
                if (n.kind === "folder")
                    this.invalidateDir(adapter.id, n.path);
            }
            await this.revalidateCurrent();
        }
        catch (error) {
            this.mutationError = error instanceof Error ? error.message : String(error);
            await this.revalidateCurrent();
        }
    }
    async createFolder(name) {
        const adapter = this.currentAdapter;
        const loc = this.location;
        if (!adapter?.mkdir || loc.type !== "path" || !adapter.capabilities.mkdir) {
            return;
        }
        this.mutationError = undefined;
        try {
            await adapter.mkdir(loc.path, name ?? "Nieuwe map");
            await this.revalidateCurrent();
        }
        catch (error) {
            this.mutationError = error instanceof Error ? error.message : String(error);
            await this.revalidateCurrent();
        }
    }
    /**
     * Invalideert een map-listing én alles daaronder (prefix), zodat mutaties
     * in submappen nooit stale caches achterlaten.
     */
    invalidateDir(adapterId, dir) {
        this.cache.invalidate(`path:${adapterId}:${dir}`);
    }
    // ---- weergave ---------------------------------------------------------------
    setViewMode(mode) {
        this.viewMode = mode;
        this.commit();
    }
    toggleSort(key) {
        this.sort =
            this.sort.key === key
                ? { key, direction: this.sort.direction === "asc" ? "desc" : "asc" }
                : { key, direction: "asc" };
        this.listing = { ...this.listing, nodes: this.applySort(this.listing.nodes) };
        this.commit();
    }
}
//# sourceMappingURL=file-browser-store.js.map