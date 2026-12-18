/**
 * Pad-utilities voor de FileBrowser. Conventie: mappen eindigen op "/",
 * de root is "/". Bestanden eindigen nooit op "/".
 */
/** Zorgt dat een map-pad op "/" eindigt. */
export declare function ensureDirPath(path: string): string;
/** Bovenliggende map van een pad ("/a/b/" → "/a/", "/a/b.txt" → "/a/"). */
export declare function parentPath(path: string): string;
/** Leaf-naam van een pad ("/a/b/" → "b", "/a/b.txt" → "b.txt"). */
export declare function baseName(path: string): string;
/** Voegt een leaf-naam aan een map-pad toe. */
export declare function joinPath(dir: string, name: string): string;
/** Padsegmenten zonder root ("/a/b/" → ["a", "b"]). */
export declare function pathSegments(path: string): string[];
/** Is `path` de opgegeven map of een afstammeling daarvan? */
export declare function isWithin(path: string, dir: string): boolean;
/** Extensie van een bestandsnaam, lowercase, zonder punt ("" bij geen extensie). */
export declare function extensionOf(name: string): string;
//# sourceMappingURL=paths.d.ts.map