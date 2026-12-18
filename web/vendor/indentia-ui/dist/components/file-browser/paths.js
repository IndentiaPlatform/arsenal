/**
 * Pad-utilities voor de FileBrowser. Conventie: mappen eindigen op "/",
 * de root is "/". Bestanden eindigen nooit op "/".
 */
/** Zorgt dat een map-pad op "/" eindigt. */
export function ensureDirPath(path) {
    if (path === "" || path === "/")
        return "/";
    return path.endsWith("/") ? path : `${path}/`;
}
/** Bovenliggende map van een pad ("/a/b/" → "/a/", "/a/b.txt" → "/a/"). */
export function parentPath(path) {
    const dir = ensureDirPath(path);
    const trimmed = dir === path && !path.endsWith("/") ? path : dir.slice(0, -1);
    const idx = trimmed.lastIndexOf("/");
    return idx <= 0 ? "/" : trimmed.slice(0, idx + 1);
}
/** Leaf-naam van een pad ("/a/b/" → "b", "/a/b.txt" → "b.txt"). */
export function baseName(path) {
    const trimmed = path.endsWith("/") ? path.slice(0, -1) : path;
    const idx = trimmed.lastIndexOf("/");
    return idx < 0 ? trimmed : trimmed.slice(idx + 1);
}
/** Voegt een leaf-naam aan een map-pad toe. */
export function joinPath(dir, name) {
    return `${ensureDirPath(dir)}${name}`;
}
/** Padsegmenten zonder root ("/a/b/" → ["a", "b"]). */
export function pathSegments(path) {
    return path.split("/").filter(Boolean);
}
/** Is `path` de opgegeven map of een afstammeling daarvan? */
export function isWithin(path, dir) {
    return path.startsWith(ensureDirPath(dir));
}
/** Extensie van een bestandsnaam, lowercase, zonder punt ("" bij geen extensie). */
export function extensionOf(name) {
    const idx = name.lastIndexOf(".");
    if (idx <= 0 || idx === name.length - 1)
        return "";
    return name.slice(idx + 1).toLowerCase();
}
//# sourceMappingURL=paths.js.map