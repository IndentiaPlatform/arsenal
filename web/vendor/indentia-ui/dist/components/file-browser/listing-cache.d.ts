/**
 * ListingCache — in-memory cache voor folder-listings met
 * stale-while-revalidate-semantiek. Maakt de browser snappy bij trage bronnen
 * (S3, IndentiaGraph): een eerder bezochte map toont direct uit cache en wordt
 * op de achtergrond hervalideerd; `prefetch` warmt de cache al vóór navigatie.
 *
 * De cache is bewust framework-vrij en deelbaar: consumers mogen één instantie
 * op module-niveau houden zodat hij route-wissels en unmounts overleeft.
 */
import type { FileNode } from "./types.js";
export type CachedListing = {
    nodes: FileNode[];
    nextToken?: string;
    /** Epoch-ms van de laatste succesvolle (her)validatie. */
    fetchedAt: number;
};
export type ListingCacheOptions = {
    /** Hoe lang een entry "vers" is (geen achtergrond-revalidate). Default 30s. */
    ttlMs?: number;
    /** Maximale entries; oudste (LRU) wordt verwijderd. Default 200. */
    maxEntries?: number;
};
export declare class ListingCache {
    private entries;
    private readonly ttlMs;
    private readonly maxEntries;
    constructor(opts?: ListingCacheOptions);
    get(key: string): CachedListing | undefined;
    /** Entry aanwezig maar mogelijk stale? → tonen + revalideren. */
    isFresh(key: string, now?: number): boolean;
    set(key: string, listing: Omit<CachedListing, "fetchedAt">): void;
    /** Voegt een vervolgpagina toe aan een bestaande entry (paginatie). */
    append(key: string, page: {
        nodes: FileNode[];
        nextToken?: string;
    }): void;
    /** Verwijdert één key, of alle keys met dit prefix. */
    invalidate(keyOrPrefix: string): void;
    /**
     * Optimistische update van alle gecachede listings die matchen: mutaties
     * voelen direct aan, de achtergrond-revalidate corrigeert eventuele drift.
     */
    patchAll(fn: (nodes: FileNode[], key: string) => FileNode[]): void;
    clear(): void;
}
export declare function createListingCache(opts?: ListingCacheOptions): ListingCache;
//# sourceMappingURL=listing-cache.d.ts.map