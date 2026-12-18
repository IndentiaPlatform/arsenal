/**
 * MemoryAdapter — volledig in-memory bestandssysteem achter de
 * `FileSystemAdapter`-interface. Dient drie doelen:
 * 1. realistische, stateful Storybook-stories (kopiëren/plakken werkt echt);
 * 2. tests van de store zonder netwerk;
 * 3. referentie-implementatie voor echte adapters (S3-BFF, medaillon-index).
 *
 * `latencyMs` simuleert een trage bron om de SWR-cache in actie te zien.
 */
import { baseName } from "./paths.js";
import { type FileNode, type FileSystemAdapter } from "./types.js";
/** Seed-node voor de initiele boom; `id` en `path` worden afgeleid. */
export type MemorySeedNode = Omit<FileNode, "id" | "path"> & {
    id?: string;
    children?: MemorySeedNode[];
};
export type MemoryAdapterOptions = {
    id?: string;
    label?: string;
    icon?: FileSystemAdapter["icon"];
    nodes: MemorySeedNode[];
    /** Gesimuleerde vertraging per call (ms) — toont het cachegedrag. */
    latencyMs?: number;
};
/** De memory-adapter implementeert álle optionele methoden — handig voor tests. */
export type MemoryAdapter = FileSystemAdapter & Required<Pick<FileSystemAdapter, "copy" | "move" | "rename" | "delete" | "mkdir" | "downloadUrl" | "search">>;
export declare function createMemoryAdapter(opts: MemoryAdapterOptions): MemoryAdapter;
/** Hulpfunctie voor seeds: korte factory voor bestands-nodes. */
export declare function seedFile(name: string, extra?: Partial<MemorySeedNode>): MemorySeedNode;
/** Hulpfunctie voor seeds: korte factory voor map-nodes. */
export declare function seedFolder(name: string, children?: MemorySeedNode[], extra?: Partial<MemorySeedNode>): MemorySeedNode;
/** BaseName re-export voor consumers die paden tonen. */
export { baseName };
//# sourceMappingURL=memory-adapter.d.ts.map