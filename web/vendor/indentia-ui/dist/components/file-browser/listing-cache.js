export class ListingCache {
    entries = new Map();
    ttlMs;
    maxEntries;
    constructor(opts = {}) {
        this.ttlMs = opts.ttlMs ?? 30_000;
        this.maxEntries = opts.maxEntries ?? 200;
    }
    get(key) {
        const entry = this.entries.get(key);
        if (entry) {
            // LRU: opnieuw achteraan zetten.
            this.entries.delete(key);
            this.entries.set(key, entry);
        }
        return entry;
    }
    /** Entry aanwezig maar mogelijk stale? → tonen + revalideren. */
    isFresh(key, now = Date.now()) {
        const entry = this.entries.get(key);
        return entry !== undefined && now - entry.fetchedAt < this.ttlMs;
    }
    set(key, listing) {
        this.entries.delete(key);
        this.entries.set(key, { ...listing, fetchedAt: Date.now() });
        while (this.entries.size > this.maxEntries) {
            const oldest = this.entries.keys().next().value;
            if (oldest === undefined)
                break;
            this.entries.delete(oldest);
        }
    }
    /** Voegt een vervolgpagina toe aan een bestaande entry (paginatie). */
    append(key, page) {
        const entry = this.entries.get(key);
        if (!entry)
            return;
        entry.nodes = [...entry.nodes, ...page.nodes];
        entry.nextToken = page.nextToken;
        entry.fetchedAt = Date.now();
    }
    /** Verwijdert één key, of alle keys met dit prefix. */
    invalidate(keyOrPrefix) {
        if (this.entries.delete(keyOrPrefix))
            return;
        for (const key of this.entries.keys()) {
            if (key.startsWith(keyOrPrefix))
                this.entries.delete(key);
        }
    }
    /**
     * Optimistische update van alle gecachede listings die matchen: mutaties
     * voelen direct aan, de achtergrond-revalidate corrigeert eventuele drift.
     */
    patchAll(fn) {
        for (const [key, entry] of this.entries) {
            entry.nodes = fn(entry.nodes, key);
        }
    }
    clear() {
        this.entries.clear();
    }
}
export function createListingCache(opts) {
    return new ListingCache(opts);
}
//# sourceMappingURL=listing-cache.js.map